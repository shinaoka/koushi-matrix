#!/usr/bin/env node
// Fail when a headless Core QA scenario registered in registry.rs is covered
// by no automated lane (`all`, PR CI, nightly) and has no written exclusion.

import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  laneCoverageViolations,
  registeredScenarios,
  scenarioCoverage
} from "./lib/headless-qa-lanes.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const registryPath = join(
  repoRoot,
  "crates/koushi-qa/src/bin/headless_core_qa/registry.rs"
);

const registrySource = readFileSync(registryPath, "utf8");
const registered = registeredScenarios(registrySource);
// #2245: the local QA runner derives its fixed-SDK skip and its `--core`
// admission guards from `QaScenario::coverage`, so a registered scenario the
// table does not classify would leave one of them stale. `scenarioCoverage`
// throws instead of defaulting.
const coverage = scenarioCoverage(registrySource);
const violations = laneCoverageViolations(registered);
if (violations.length > 0) {
  for (const violation of violations) console.error(`headless QA lanes: ${violation}`);
  console.error("Update scripts/lib/headless-qa-lanes.mjs (see docs/agents/qa-lanes.md).");
  process.exit(1);
}
const coreOnly = [...coverage].filter(([, role]) => role === "CoreOnly").map(([name]) => name);
console.log(
  `headless QA lanes ok (${registered.length} scenarios, ${coverage.size} classified, ` +
    `${coreOnly.length} core-only)`
);
