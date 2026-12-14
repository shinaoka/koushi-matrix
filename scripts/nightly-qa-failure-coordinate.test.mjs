#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  FAILURE_PREFIX,
  bulletLines,
  coordinateFromLogs,
  emptyCoordinate,
  inlineDetail,
  lastFailureLine,
  parseFailureCoordinate,
  render
} from "./nightly-qa-failure-coordinate.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const scriptPath = join(repoRoot, "scripts", "nightly-qa-failure-coordinate.mjs");

// The exact shape scripts/lib/qa-output-artifacts.mjs writes on a non-zero core
// child exit, after the runner's own private-data validation accepted it.
const multiWordStage =
  "Headless core QA failed: anchored live tail Core never reported the live tail: " +
  "scenario=live_signals expected=live_signals=ok observed=avatar_window_requests=ok";

test("a multi-word stage survives whole, not truncated at its first word", () => {
  assert.equal(parseFailureCoordinate(multiWordStage).stage, "anchored live tail Core never reported the live tail");
  // The defect: `sed -E 's/…([^: ]+).*/\1/'` kept only "anchored".
  assert.notEqual(parseFailureCoordinate(multiWordStage).stage, "anchored");
});

test("the three coordinate fields are extracted in order", () => {
  assert.deepEqual(parseFailureCoordinate(multiWordStage).fields, [
    "scenario=live_signals",
    "expected=live_signals=ok",
    "observed=avatar_window_requests=ok"
  ]);
});

test("a line with no coordinate fields yields the stage only", () => {
  const coordinate = parseFailureCoordinate(
    "Headless core QA failed: history recovery crash replay: timed out waiting for replay"
  );
  assert.deepEqual(coordinate, {
    stage: "history recovery crash replay",
    fields: []
  });
  assert.equal(inlineDetail(coordinate), " (stage `history recovery crash replay`)");
  assert.deepEqual(bulletLines(coordinate), ["- Failing stage: `history recovery crash replay`"]);
});

test("a missing line yields the stage-unknown fallback and no fields", () => {
  assert.deepEqual(coordinateFromLogs([]), emptyCoordinate());
  assert.deepEqual(coordinateFromLogs(["homeserver booted\nno failure here\n"]), {
    stage: "unknown",
    fields: []
  });
  assert.equal(inlineDetail(emptyCoordinate()), " (stage `unknown`)");
  assert.deepEqual(bulletLines(emptyCoordinate()), ["- Failing stage: `unknown`"]);
});

test("an unparsable line falls back instead of quoting a fragment of it", () => {
  // A stage clause outside the producer's shape (identifier, path, punctuation)
  // is rejected whole rather than sanitised into something quotable.
  for (const line of [
    `${FAILURE_PREFIX}@alice:example.org crashed: scenario=live_signals`,
    `${FAILURE_PREFIX}/home/user/repo/target: boom: scenario=live_signals`,
    `${FAILURE_PREFIX}   : scenario=live_signals`,
    `${FAILURE_PREFIX}${"a".repeat(81)}: scenario=live_signals`,
    "some other prefix Headless core QA failed: anchored tail: scenario=live_signals",
    ""
  ]) {
    assert.deepEqual(parseFailureCoordinate(line), emptyCoordinate(), line);
  }
});

test("nothing outside the stage and the three fields is echoed", () => {
  const noisy =
    "[koushi] debug: device_id=ABC123 password=s3cret\n" +
    "Headless core QA failed: anchored tail: scenario=live_signals " +
    "expected=live_signals=ok observed=avatar_window_requests=ok " +
    "progress=none extra=leak-secret password=s3cret\n";
  const coordinate = coordinateFromLogs([noisy]);
  assert.deepEqual(coordinate, {
    stage: "anchored tail",
    fields: [
      "scenario=live_signals",
      "expected=live_signals=ok",
      "observed=avatar_window_requests=ok"
    ]
  });
  const rendered = `${inlineDetail(coordinate)}\n${bulletLines(coordinate).join("\n")}`;
  for (const leaked of ["progress=none", "extra=leak-secret", "s3cret", "ABC123", "[koushi]", "device_id="]) {
    assert.ok(!rendered.includes(leaked), `quoted ${leaked}: ${rendered}`);
  }
});

test("only the last failure line across the logs is consumed", () => {
  assert.equal(
    lastFailureLine([
      "Headless core QA failed: first stage: scenario=avatar_demand\n",
      "Headless core QA failed: second stage: scenario=live_signals\n"
    ]),
    "Headless core QA failed: second stage: scenario=live_signals"
  );
});

test("the two rendered forms are what the issue body and comment splice in", () => {
  const coordinate = parseFailureCoordinate(multiWordStage);
  assert.equal(
    render("inline", coordinate),
    " (stage `anchored live tail Core never reported the live tail`; " +
      "coordinate `scenario=live_signals expected=live_signals=ok observed=avatar_window_requests=ok`)"
  );
  assert.deepEqual(bulletLines(coordinate), [
    "- Failing stage: `anchored live tail Core never reported the live tail`",
    "- Failing coordinate: `scenario=live_signals expected=live_signals=ok observed=avatar_window_requests=ok`"
  ]);
});

test("the CLI stays exit 0 and reports the fallback for unreadable logs", () => {
  const directory = mkdtempSync(join(tmpdir(), "nightly-qa-coordinate-"));
  try {
    const missing = join(directory, "core-core-stderr.log");
    const empty = join(directory, "empty-core-stderr.log");
    writeFileSync(empty, "");
    for (const args of [["--format=inline", missing], ["--format=bullets", empty], []]) {
      const result = spawnSync(process.execPath, [scriptPath, ...args], { encoding: "utf8" });
      assert.equal(result.status, 0, result.stderr);
      assert.match(result.stdout, /stage:? `unknown`/);
      assert.doesNotMatch(result.stdout, /scenario=|expected=|observed=/);
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("an outer timeout coordinate surfaces the named failing scenario in inline and bullet output", () => {
  const line =
    "Headless core QA failed: timeout all: " +
    "scenario=scheduled_send expected=scheduled_fire=ok observed=scheduled_cancel=ok";
  const coordinate = parseFailureCoordinate(line);
  assert.deepEqual(coordinate, {
    stage: "timeout all",
    fields: [
      "scenario=scheduled_send",
      "expected=scheduled_fire=ok",
      "observed=scheduled_cancel=ok"
    ]
  });
  assert.equal(
    render("inline", coordinate),
    " (stage `timeout all`; coordinate `scenario=scheduled_send expected=scheduled_fire=ok observed=scheduled_cancel=ok`)"
  );
});

test("an internal per-stage timeout coordinate surfaces stage and scenario fields cleanly", () => {
  const line =
    "Headless core QA failed: scheduled_send stage timed out: " +
    "scenario=scheduled_send expected=scheduled_fire=ok observed=scheduled_cancel=ok";
  const coordinate = parseFailureCoordinate(line);
  assert.deepEqual(coordinate, {
    stage: "scheduled_send stage timed out",
    fields: [
      "scenario=scheduled_send",
      "expected=scheduled_fire=ok",
      "observed=scheduled_cancel=ok"
    ]
  });
  assert.equal(
    render("inline", coordinate),
    " (stage `scheduled_send stage timed out`; coordinate `scenario=scheduled_send expected=scheduled_fire=ok observed=scheduled_cancel=ok`)"
  );
});
