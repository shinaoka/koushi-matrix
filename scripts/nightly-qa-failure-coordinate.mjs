#!/usr/bin/env node
// Render the failure coordinate the nightly aggregate lane quotes into its
// issue (#2277). The line it reads is written by
// scripts/lib/qa-output-artifacts.mjs (`writeFailedQaCoordinate`) and has
// already passed the runner's own private-data validation at its call site
// (scripts/desktop-headless-local-qa.mjs, `validate: (output) => …`), so this
// script is a *consumer*: it does not re-validate and never widens what may be
// quoted. It keeps the stage clause and the three known coordinate fields, and
// drops every other byte of the log.
//
//   node scripts/nightly-qa-failure-coordinate.mjs --format=inline <logs...>
//   node scripts/nightly-qa-failure-coordinate.mjs --format=bullets <logs...>
//
// `inline` is spliced straight after ``on `SERVER` `` in a one-line comment;
// `bullets` is the `- Failing …` block of the issue body. Both fall back to
// `stage unknown` with no fields when no usable line exists, and the script
// always exits 0: the aggregate lane must never fail on its own reporting.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const FAILURE_PREFIX = "Headless core QA failed: ";
export const UNKNOWN_STAGE = "unknown";

// Mirrors the producer's stage shape (scripts/lib/qa-output-artifacts.mjs): a
// stable phrase, never free-form child text, so a fragment of a Matrix
// identifier or a local path can never be quoted here even if a log line were
// written by something other than the validated writer.
const STAGE_SHAPE = /^[A-Za-z0-9 _-]+$/;
const MAX_STAGE_LENGTH = 80;

// The three fields the writer emits, each matched whole and in a fixed order.
// `progress=none` (the no-progress fallback) and any other token are not
// coordinate fields and are not quoted.
const FIELD_SHAPES = [
  ["scenario", /^scenario=[a-z0-9_]+$/],
  ["expected", /^expected=[a-z0-9_]+=ok$/],
  ["observed", /^observed=[a-z0-9_]+=ok$/]
];

export function emptyCoordinate() {
  return { stage: UNKNOWN_STAGE, fields: [] };
}

/** The last `Headless core QA failed: ` line across the logs, in argument order. */
export function lastFailureLine(texts) {
  let line;
  for (const text of texts) {
    for (const entry of String(text ?? "").split(/\r?\n/)) {
      if (entry.startsWith(FAILURE_PREFIX)) line = entry;
    }
  }
  return line;
}

/**
 * Split a validated failure line into its stage and its coordinate fields.
 * An unusable stage clause (empty, over-long, or outside the stage shape) makes
 * the whole line unusable, so the caller falls back instead of quoting a
 * fragment of it.
 */
export function parseFailureCoordinate(line) {
  if (typeof line !== "string" || !line.startsWith(FAILURE_PREFIX)) {
    return emptyCoordinate();
  }
  const rest = line.slice(FAILURE_PREFIX.length);
  const separator = rest.indexOf(":");
  const clause = (separator === -1 ? rest : rest.slice(0, separator)).trim();
  if (clause === "" || clause.length > MAX_STAGE_LENGTH || !STAGE_SHAPE.test(clause)) {
    return emptyCoordinate();
  }
  const words = (separator === -1 ? "" : rest.slice(separator + 1)).split(/\s+/);
  const fields = FIELD_SHAPES.flatMap(([, shape]) => words.filter((word) => shape.test(word)).slice(0, 1));
  return { stage: clause, fields };
}

export function coordinateFromLogs(texts) {
  return parseFailureCoordinate(lastFailureLine(texts));
}

/** `stage \`…\`` plus, when present, `coordinate \`scenario=… expected=… observed=…\``. */
export function coordinateSummary({ stage, fields }) {
  return fields.length === 0
    ? `stage \`${stage}\``
    : `stage \`${stage}\`; coordinate \`${fields.join(" ")}\``;
}

/** The parenthetical a one-line issue comment appends, leading space included. */
export function inlineDetail(coordinate) {
  return ` (${coordinateSummary(coordinate)})`;
}

/** The `- Failing …` bullet lines of the issue body. */
export function bulletLines({ stage, fields }) {
  const lines = [`- Failing stage: \`${stage}\``];
  if (fields.length > 0) lines.push(`- Failing coordinate: \`${fields.join(" ")}\``);
  return lines;
}

export function render(format, coordinate) {
  if (format === "inline") return inlineDetail(coordinate);
  return bulletLines(coordinate).join("\n");
}

function optionValue(name) {
  const prefix = `${name}=`;
  return process.argv.slice(2).find((arg) => arg.startsWith(prefix))?.slice(prefix.length);
}

function readLog(path) {
  try {
    return readFileSync(path, "utf8");
  } catch {
    // A glob that matched nothing, or an unreadable artifact, is simply no line.
    return "";
  }
}

function main() {
  const format = optionValue("--format") ?? "inline";
  if (format !== "inline" && format !== "bullets") {
    console.error("usage: nightly-qa-failure-coordinate.mjs --format=inline|bullets <logs...>");
    process.exit(2);
  }
  const paths = process.argv.slice(2).filter((arg) => !arg.startsWith("--"));
  try {
    process.stdout.write(`${render(format, coordinateFromLogs(paths.map(readLog)))}\n`);
  } catch {
    process.stdout.write(`${render(format, emptyCoordinate())}\n`);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
