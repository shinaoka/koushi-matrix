#!/usr/bin/env node
//
// Builds the unsigned per-user Windows installer for the official native
// client from a built binary and its helpers:
//
//   release-windows.mjs VERSION HELPERS BINARY OUTDIR
//
// HELPERS holds koushi-mcp.exe and koushi.exe. Writes
// Koushi-windows-x64-unsigned.exe and its .sha256 into OUTDIR. Needs NSIS
// (`makensis`, or MAKENSIS=/path/to/makensis).

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "../../..");

export function numericVersion(version) {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/.exec(version ?? "");
  if (!match) throw new Error(`not a release version: ${version}`);
  const tail = (match[4] ?? "").match(/(\d+)$/)?.[1] ?? "0";
  return `${match[1]}.${match[2]}.${match[3]}.${Math.min(Number(tail), 65535)}`;
}

function main() {
  const [version, helpers, binary, outdir] = process.argv.slice(2);
  if (!version || !helpers || !binary || !outdir) {
    console.error("usage: release-windows.mjs VERSION HELPERS BINARY OUTDIR");
    process.exit(2);
  }
  const helpersPath = resolve(helpers);
  const binaryPath = resolve(binary);
  const outPath = resolve(outdir);
  for (const file of [
    binaryPath,
    join(helpersPath, "koushi-mcp.exe"),
    join(helpersPath, "koushi.exe")
  ]) {
    if (!existsSync(file)) throw new Error(`missing file: ${file}`);
  }
  const icon = join(repoRoot, "apps/desktop/src-tauri/icons/icon.ico");
  if (!existsSync(icon)) throw new Error(`missing icon: ${icon}`);
  mkdirSync(outPath, { recursive: true });
  const installer = join(outPath, "Koushi-windows-x64-unsigned.exe");
  const script = join(here, "windows-installer.nsi");
  const makensis = process.env.MAKENSIS || "makensis";
  const args = [
    `-DVERSION=${version}`,
    `-DVERSION_NUMERIC=${numericVersion(version)}`,
    `-DBINARY=${binaryPath}`,
    `-DHELPERS=${helpersPath}`,
    `-DICON=${icon}`,
    `-DOUTFILE=${installer}`,
    script
  ];
  const result = spawnSync(makensis, args, { stdio: "inherit" });
  if (result.error) {
    throw new Error(`could not run ${makensis}: ${result.error.message}`);
  }
  if (result.status !== 0) throw new Error(`makensis failed with ${result.status}`);
  const digest = createHash("sha256").update(readFileSync(installer)).digest("hex");
  writeFileSync(`${installer}.sha256`, `${digest}  ${installer.split(/[\\/]/).pop()}\n`);
  console.log(installer);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(`release-windows: ${error.message}`);
    process.exit(1);
  }
}
