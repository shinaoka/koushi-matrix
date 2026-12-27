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

test("a Mac-only run keeps another system's entry at the same version and refuses to drop it at a new version", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-manifest-existing-"));
  try {
    const signature = join(directory, "artifact.sig");
    const existing = join(directory, "existing.json");
    const output = join(directory, "latest-beta.json");
    writeFileSync(signature, "mac-signature");
    writeFileSync(
      existing,
      JSON.stringify({
        version: "1.2.3-beta.1",
        platforms: {
          "darwin-aarch64": { url: "https://example.invalid/old-mac", signature: "old-mac" },
          "windows-x86_64": { url: "https://example.invalid/windows.exe", signature: "windows-signature" }
        }
      })
    );
    const macOnly = [
      "scripts/desktop-updater-manifest.mjs", "--version", "1.2.3-beta.1",
      "--target", "darwin-aarch64", "--url", "https://example.invalid/mac",
      "--signature-file", signature, "--existing", existing, "--output", output
    ];
    const same = spawnSync(process.execPath, macOnly, { encoding: "utf8" });
    assert.equal(same.status, 0, same.stderr);
    const sameManifest = JSON.parse(readFileSync(output, "utf8"));
    assert.equal(sameManifest.version, "1.2.3-beta.1");
    assert.deepEqual(Object.keys(sameManifest.platforms), ["darwin-aarch64", "windows-x86_64"]);
    assert.equal(sameManifest.platforms["darwin-aarch64"].signature, "mac-signature");
    assert.equal(sameManifest.platforms["windows-x86_64"].signature, "windows-signature");

    const newerMacOnly = [...macOnly];
    newerMacOnly[newerMacOnly.indexOf("1.2.3-beta.1")] = "1.2.3-beta.2";
    const refused = spawnSync(process.execPath, newerMacOnly, { encoding: "utf8" });
    assert.notEqual(refused.status, 0);
    assert.match(refused.stderr, /refusing to drop entries or mix versions/);

    const both = [
      ...macOnly,
      "--target", "windows-x86_64", "--url", "https://example.invalid/new-windows.exe",
      "--signature-file", signature
    ];
    both[both.indexOf("1.2.3-beta.1")] = "1.2.3-beta.2";
    const next = spawnSync(process.execPath, both, { encoding: "utf8" });
    assert.equal(next.status, 0, next.stderr);
    const nextManifest = JSON.parse(readFileSync(output, "utf8"));
    assert.equal(nextManifest.version, "1.2.3-beta.2");
    assert.equal(nextManifest.platforms["windows-x86_64"].signature, "mac-signature");
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("Windows is always the last platform entry and a single-system run keeps the others", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-manifest-order-"));
  try {
    const signature = join(directory, "artifact.sig");
    const existing = join(directory, "existing.json");
    const output = join(directory, "latest-beta.json");
    writeFileSync(signature, "new-signature");
    writeFileSync(
      existing,
      JSON.stringify({
        version: "1.2.3-beta.1",
        platforms: {
          "darwin-aarch64": { url: "https://example.invalid/mac", signature: "mac" },
          "linux-x86_64": { url: "https://example.invalid/linux", signature: "linux" },
          "windows-x86_64": { url: "https://example.invalid/windows.exe", signature: "windows" }
        }
      })
    );
    const linuxOnly = [
      "scripts/desktop-updater-manifest.mjs", "--version", "1.2.3-beta.1",
      "--target", "linux-x86_64", "--url", "https://example.invalid/new-linux",
      "--signature-file", signature, "--existing", existing, "--output", output
    ];
    const result = spawnSync(process.execPath, linuxOnly, { encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(readFileSync(output, "utf8"));
    assert.deepEqual(Object.keys(manifest.platforms),
      ["darwin-aarch64", "linux-x86_64", "windows-x86_64"]);
    assert.equal(manifest.platforms["darwin-aarch64"].signature, "mac");
    assert.equal(manifest.platforms["linux-x86_64"].signature, "new-signature");
    assert.equal(manifest.platforms["windows-x86_64"].signature, "windows");

    const windowsFirst = [
      "scripts/desktop-updater-manifest.mjs", "--version", "1.2.3-beta.2",
      "--target", "windows-x86_64", "--url", "https://example.invalid/new-windows.exe",
      "--signature-file", signature,
      "--target", "darwin-aarch64", "--url", "https://example.invalid/new-mac",
      "--signature-file", signature, "--output", output
    ];
    const both = spawnSync(process.execPath, windowsFirst, { encoding: "utf8" });
    assert.equal(both.status, 0, both.stderr);
    assert.deepEqual(Object.keys(JSON.parse(readFileSync(output, "utf8")).platforms),
      ["darwin-aarch64", "windows-x86_64"]);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("the beta feed never rolls back to an older version", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-manifest-rollback-"));
  try {
    const signature = join(directory, "artifact.sig");
    const existing = join(directory, "existing.json");
    const output = join(directory, "latest-beta.json");
    writeFileSync(signature, "signature");
    writeFileSync(
      existing,
      JSON.stringify({
        version: "1.2.3-beta.10",
        platforms: {
          "darwin-aarch64": { url: "https://example.invalid/mac", signature: "mac" },
          "windows-x86_64": { url: "https://example.invalid/windows.exe", signature: "windows" }
        }
      })
    );
    const run = (nextVersion) => spawnSync(process.execPath, [
      "scripts/desktop-updater-manifest.mjs", "--version", nextVersion,
      "--target", "darwin-aarch64", "--url", "https://example.invalid/mac",
      "--signature-file", signature,
      "--target", "windows-x86_64", "--url", "https://example.invalid/windows.exe",
      "--signature-file", signature,
      "--existing", existing, "--output", output
    ], { encoding: "utf8" });

    const older = run("1.2.3-beta.9");
    assert.notEqual(older.status, 0);
    assert.match(older.stderr, /newer version 1\.2\.3-beta\.10/);
    assert.equal(run("1.2.3-beta.10").status, 0);
    assert.equal(run("1.2.3-beta.11").status, 0);
    assert.equal(run("1.2.3").status, 0);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
