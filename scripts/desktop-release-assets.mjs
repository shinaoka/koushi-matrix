#!/usr/bin/env node
//
// Asset selection for the release job (#2268). `--directory` is the merged
// `download-artifact` directory, which the publish job also fills with the
// `latest.json` and `latest-beta.json` updater manifests.
//
//   --list stable  every file in the directory except `latest-beta.json`
//   --list beta    the signed update payload plus `latest-beta.json`
//
// So an unrecognised extra file (`release-*` artifact) lands on the stable
// tagged release only: the stable release stays complete, the beta channel
// stays a short explicit list. A missing expected file is an error, so a short
// release never ships. Prints one path per line, sorted, for the workflow.

import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";

const BETA_MANIFEST = "latest-beta.json";
const STABLE_MANIFEST = "latest.json";
// The beta manifest points at these two signed payloads and nothing else.
const BETA_ASSETS = [
  "Koushi-macos-arm64.app.tar.gz",
  "Koushi-macos-arm64.app.tar.gz.sig",
  "Koushi-windows-x64-unsigned.exe",
  "Koushi-windows-x64-unsigned.exe.sig",
  BETA_MANIFEST
];

function fail(message) {
  console.error(message);
  process.exit(1);
}

function value(name) {
  const index = process.argv.indexOf(name);
  if (index === -1 || process.argv[index + 1] === undefined) fail(`missing ${name}`);
  return process.argv[index + 1];
}

function requirePresent(names) {
  for (const name of names) {
    if (!existsSync(join(directory, name))) fail(`missing asset: ${join(directory, name)}`);
  }
}

const directory = value("--directory");
const list = value("--list");

let selected;
if (list === "stable") {
  selected = readdirSync(directory)
    .filter((name) => name !== BETA_MANIFEST)
    .sort();
  requirePresent([STABLE_MANIFEST]);
} else if (list === "beta") {
  requirePresent(BETA_ASSETS);
  selected = BETA_ASSETS;
} else {
  fail(`invalid --list ${list}`);
}

process.stdout.write(selected.map((name) => `${join(directory, name)}\n`).join(""));
