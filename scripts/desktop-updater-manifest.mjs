#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";

const values = new Map();
const entries = [];
let entry;
for (let index = 2; index < process.argv.length; index += 2) {
  const name = process.argv[index];
  const value = process.argv[index + 1];
  if (!name?.startsWith("--") || value === undefined) {
    fail("arguments must be --name value pairs");
  }
  if (name === "--target") {
    entry = { target: value };
    entries.push(entry);
  } else if (name === "--url" || name === "--signature-file") {
    if (!entry) fail(`${name} must follow --target`);
    if (entry[name]) fail(`duplicate ${name}`);
    entry[name] = value;
  } else {
    if (!["--version", "--output", "--existing"].includes(name) || values.has(name)) fail(`invalid argument ${name}`);
    values.set(name, value);
  }
}

const version = required("--version");
const output = required("--output");

if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version)) {
  fail(`invalid SemVer: ${version}`);
}
if (!entries.length) fail("missing --target");
// Windows goes last in the feed: its entry moves every Windows installation
// that includes pre-releases to the native client by itself.
const allowedTargets = ["darwin-aarch64", "linux-x86_64", "windows-x86_64"];
const platforms = {};
for (const entry of entries) {
  const target = entry.target;
  if (!allowedTargets.includes(target) || Object.hasOwn(platforms, target)) {
    fail(`invalid or duplicate target: ${target}`);
  }
  const url = entry["--url"];
  if (!url?.startsWith("https://")) fail("update URL must use HTTPS");
  if (!entry["--signature-file"]) fail("missing --signature-file");
  const signature = readFileSync(entry["--signature-file"], "utf8").trim();
  if (!signature) fail("signature must not be empty");
  platforms[target] = { signature, url };
}

if (values.has("--existing")) {
  let existing;
  try {
    existing = JSON.parse(readFileSync(values.get("--existing"), "utf8"));
  } catch (error) {
    fail(`cannot read existing feed: ${error.message}`);
  }
  const existingPlatforms = existing?.platforms;
  if (!existing || typeof existing.version !== "string" || !existingPlatforms || typeof existingPlatforms !== "object") {
    fail("existing feed has no version or platforms");
  }
  const preserved = Object.keys(existingPlatforms).filter((target) => !Object.hasOwn(platforms, target));
  const order = compareVersions(version, existing.version);
  if (order < 0) {
    fail(`existing feed has newer version ${existing.version}; refusing to publish older ${version}`);
  }
  if (order > 0) {
    if (preserved.length) {
      fail(
        `existing feed ${existing.version} has ${preserved.join(", ")} but this run builds only ` +
          `${Object.keys(platforms).join(", ")}; refusing to drop entries or mix versions`
      );
    }
  } else {
    for (const target of preserved) {
      const entry = existingPlatforms[target];
      if (!allowedTargets.includes(target)) fail(`invalid target in existing feed: ${target}`);
      if (!entry || typeof entry.url !== "string" || !entry.url.startsWith("https://")) {
        fail(`invalid URL for ${target} in existing feed`);
      }
      if (typeof entry.signature !== "string" || !entry.signature.trim()) {
        fail(`missing signature for ${target} in existing feed`);
      }
      platforms[target] = { signature: entry.signature, url: entry.url };
    }
  }
}

const orderedPlatforms = {};
for (const target of allowedTargets) {
  if (Object.hasOwn(platforms, target)) orderedPlatforms[target] = platforms[target];
}

writeFileSync(
  output,
  `${JSON.stringify({
    version,
    pub_date: new Date().toISOString(),
    platforms: orderedPlatforms
  }, null, 2)}\n`,
  "utf8"
);

function parseVersion(value) {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/.exec(value);
  if (!match) fail(`invalid SemVer: ${value}`);
  return {
    core: match.slice(1, 4).map(Number),
    prerelease: match[4] ? match[4].split(".") : []
  };
}

function compareVersions(left, right) {
  const a = parseVersion(left);
  const b = parseVersion(right);
  for (let index = 0; index < 3; index += 1) {
    if (a.core[index] !== b.core[index]) return a.core[index] - b.core[index];
  }
  if (!a.prerelease.length && !b.prerelease.length) return 0;
  if (!a.prerelease.length) return 1;
  if (!b.prerelease.length) return -1;
  for (let index = 0; index < Math.min(a.prerelease.length, b.prerelease.length); index += 1) {
    const x = a.prerelease[index];
    const y = b.prerelease[index];
    const xNumeric = /^\d+$/.test(x);
    const yNumeric = /^\d+$/.test(y);
    if (xNumeric && yNumeric) {
      if (Number(x) !== Number(y)) return Number(x) - Number(y);
    } else if (xNumeric !== yNumeric) {
      return xNumeric ? -1 : 1;
    } else if (x !== y) {
      return x < y ? -1 : 1;
    }
  }
  return a.prerelease.length - b.prerelease.length;
}

function required(name) {
  const value = values.get(name);
  if (!value) fail(`missing ${name}`);
  return value;
}

function fail(message) {
  console.error(`desktop-updater-manifest: ${message}`);
  process.exit(1);
}
