#!/usr/bin/env node
// Agent-facing rules that used to be prose in AGENTS.md / docs/agents and are
// now checked instead (agent-text ablation, docs/experiments/2026-12-04-*).
// Each rule carries its own rationale in the failure message, so the prose it
// replaced can go.
//
// Run standalone: node scripts/check-agent-rules.mjs
// Wired into: npm --prefix apps/desktop run lint

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

export const RULES = [
  {
    id: "no-compile-time-manifest-dir",
    pathspecs: ["crates/*.rs", "apps/*.rs", "tests/*.rs"],
    pattern: /\benv!\(\s*"CARGO_MANIFEST_DIR"\s*\)/,
    allow: [],
    why:
      'env!("CARGO_MANIFEST_DIR") records the absolute checkout path in dep-info, so kache ' +
      "rebuilds the crate in every checkout. Use include_bytes!/include_str! with a path " +
      'relative to the source file, or std::env::var_os("CARGO_MANIFEST_DIR") at run time.'
  },
  {
    id: "single-raw-html-sink",
    pathspecs: ["apps/desktop/src/*.ts", "apps/desktop/src/*.tsx"],
    pattern: /dangerouslySetInnerHTML|\.(inner|outer)HTML\s*=(?!=)|insertAdjacentHTML\(/,
    allow: ["apps/desktop/src/components/timeline/TimelineMessageBody.tsx"],
    skipTests: true,
    why:
      "Core sanitizes Matrix HTML into TimelineItem.formatted; React renders only that " +
      "Rust-owned DTO, through the one sink in TimelineMessageBody.tsx. Render through it " +
      "instead of adding another raw HTML sink."
  },
  {
    id: "send-through-timeline",
    pathspecs: ["crates/*.rs"],
    pattern: /send_queue\(\)\s*\.\s*send\(/,
    allow: [],
    why:
      "send_text must route through the SDK UI Timeline::send path. A direct " +
      "room.send_queue().send can settle SendCompleted while starving the event-driven " +
      "TimelineView of local-echo diffs."
  }
];

// The same skill is shipped to several agent harnesses; the copies must not drift.
export const MIRRORED_FILES = [
  [
    ".claude/skills/koushi-release/SKILL.md",
    ".agents/skills/koushi-release/SKILL.md",
    ".opencode/skills/koushi-release/SKILL.md"
  ]
];

export function scanSource(rule, path, source) {
  if (rule.allow.includes(path)) return [];
  if (rule.skipTests && /\.test\.tsx?$/.test(path)) return [];
  const hits = [];
  source.split("\n").forEach((line, index) => {
    const code = line.replace(/\/\/.*$/, "");
    if (rule.pattern.test(code)) hits.push(`${path}:${index + 1}: [${rule.id}] ${rule.why}`);
  });
  return hits;
}

function trackedFiles(pathspecs) {
  const out = execFileSync("git", ["ls-files", "-z", "--", ...pathspecs], { cwd: repoRoot });
  return out.toString("utf8").split("\0").filter(Boolean);
}

export function run() {
  const failures = [];
  for (const rule of RULES) {
    for (const path of trackedFiles(rule.pathspecs)) {
      if (path.startsWith("vendor/")) continue;
      failures.push(...scanSource(rule, path, readFileSync(join(repoRoot, path), "utf8")));
    }
  }
  for (const group of MIRRORED_FILES) {
    const [first, ...rest] = group.map((path) => [path, readFileSync(join(repoRoot, path))]);
    for (const [path, bytes] of rest) {
      if (!bytes.equals(first[1])) {
        failures.push(`${path}: [mirrored-skill] differs from ${first[0]}; copy one over the other`);
      }
    }
  }
  return failures;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const failures = run();
  if (failures.length > 0) {
    console.error(failures.join("\n"));
    process.exit(1);
  }
  console.log("agent rules ok");
}
