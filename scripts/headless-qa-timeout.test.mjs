import assert from "node:assert/strict";
import test from "node:test";
import { headlessStageTimeoutMs } from "./lib/headless-qa-lanes.mjs";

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
