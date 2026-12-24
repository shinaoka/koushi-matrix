import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";

test("manifest preserves both signed platform entries and rejects duplicate targets", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-manifest-"));
  try {
    const signature = join(directory, "artifact.sig");
    const output = join(directory, "latest.json");
    writeFileSync(signature, "synthetic-signature");
    const args = ["scripts/desktop-updater-manifest.mjs", "--version", "1.2.3",
      "--target", "darwin-aarch64", "--url", "https://example.invalid/mac",
      "--signature-file", signature, "--target", "windows-x86_64",
      "--url", "https://example.invalid/windows.exe", "--signature-file", signature,
      "--output", output];
    const macOnly = [...args.slice(0, args.indexOf("windows-x86_64") - 1), "--output", output];
    const macResult = spawnSync(process.execPath, macOnly, { encoding: "utf8" });
    assert.equal(macResult.status, 0, macResult.stderr);
    assert.deepEqual(Object.keys(JSON.parse(readFileSync(output, "utf8")).platforms),
      ["darwin-aarch64"]);
    const macIndex = args.indexOf("darwin-aarch64");
    const otherIndex = args.indexOf("windows-x86_64");
    for (const target of ["windows-x86_64", "linux-x86_64"]) {
      args[macIndex] = "darwin-aarch64";
      args[otherIndex] = target;
      args[otherIndex + 2] = `https://example.invalid/${target}`;
      const result = spawnSync(process.execPath, args, { encoding: "utf8" });
      assert.equal(result.status, 0, result.stderr);
      const manifest = JSON.parse(readFileSync(output, "utf8"));
      assert.deepEqual(Object.keys(manifest.platforms), ["darwin-aarch64", target]);
      assert.equal(manifest.platforms[target].signature, "synthetic-signature");
      args[macIndex] = target;
      assert.equal(spawnSync(process.execPath, args).status, 1);
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
