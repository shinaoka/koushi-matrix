import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { minimalEnvironment } from "./lib/local-homeserver-qa.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const desktopRoot = join(repoRoot, "apps/desktop");
const tauriRoot = join(desktopRoot, "src-tauri");
const tauriBinary = join(desktopRoot, "node_modules/.bin/tauri");

function readBinaryName() {
  const cargoToml = readFileSync(join(tauriRoot, "Cargo.toml"), "utf8");
  const pkgSection = cargoToml.match(/\[package\][\s\S]*?(?=\n\[|$)/)?.[0] ?? cargoToml;
  const name = pkgSection.match(/^\s*name\s*=\s*"([^"]+)"/m)?.[1];
  assert.ok(name, "expected package.name in apps/desktop/src-tauri/Cargo.toml");
  return name;
}

function findGeneratedDesktopFile(debRoot, productName) {
  for (const entry of readdirSync(debRoot, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const candidate = join(
      debRoot,
      entry.name,
      "data/usr/share/applications",
      `${productName}.desktop`
    );
    try {
      return readFileSync(candidate, "utf8");
    } catch {
      // Check sibling arch directory if present.
    }
  }
  throw new Error(`no generated ${productName}.desktop under ${debRoot}`);
}

/**
 * Derive the `.desktop` file that `tauri bundle` ships for `format` ("deb" | "rpm")
 * using `apps/desktop/src-tauri/tauri.conf.json`: `desktopTemplate` when configured,
 * otherwise `@tauri-apps/cli`'s built-in freedesktop template.
 */
function renderShippedDesktopEntry(format) {
  const rawConfig = JSON.parse(readFileSync(join(tauriRoot, "tauri.conf.json"), "utf8"));
  const binaryName = rawConfig.mainBinaryName ?? readBinaryName();
  const productName = rawConfig.productName;
  const templateRelPath = rawConfig.bundle?.linux?.[format]?.desktopTemplate ?? null;

  const scratch = mkdtempSync(join(tmpdir(), `koushi-desktop-entry-${format}-`));
  try {
    mkdirSync(join(scratch, "src-tauri/src"), { recursive: true });
    mkdirSync(join(scratch, "dist"), { recursive: true });
    mkdirSync(join(scratch, "target/release"), { recursive: true });
    cpSync(join(tauriRoot, "icons"), join(scratch, "src-tauri/icons"), { recursive: true });

    writeFileSync(
      join(scratch, "src-tauri/Cargo.toml"),
      `[package]\nname = "${binaryName}"\nversion = "${rawConfig.version}"\nedition = "2024"\n`
    );
    writeFileSync(join(scratch, "src-tauri/src/main.rs"), "fn main() {}\n");
    writeFileSync(join(scratch, "target/release", binaryName), "#!/bin/sh\n", { mode: 0o755 });
    writeFileSync(join(scratch, "dist/index.html"), "<!doctype html>\n");

    const conf = structuredClone(rawConfig);
    conf.build = {
      ...conf.build,
      beforeBuildCommand: undefined,
      beforeBundleCommand: undefined,
      frontendDist: "../dist"
    };
    if (conf.app?.security?.assetProtocol) {
      // Keep the test offline: bundling with assetProtocol enabled downloads libgsttauriasset.so.
      conf.app.security.assetProtocol.enable = false;
    }
    if (templateRelPath) {
      const stagedTemplate = join(scratch, "src-tauri/custom.desktop");
      copyFileSync(resolve(tauriRoot, templateRelPath), stagedTemplate);
      conf.bundle = {
        ...conf.bundle,
        linux: {
          ...conf.bundle?.linux,
          deb: {
            ...conf.bundle?.linux?.deb,
            desktopTemplate: "./custom.desktop"
          }
        }
      };
    } else if (conf.bundle?.linux?.deb) {
      delete conf.bundle.linux.deb.desktopTemplate;
    }
    writeFileSync(join(scratch, "src-tauri/tauri.conf.json"), JSON.stringify(conf));

    const result = spawnSync(tauriBinary, ["bundle", "--bundles", "deb", "--no-sign", "--ci"], {
      cwd: join(scratch, "src-tauri"),
      env: {
        ...minimalEnvironment(),
        CARGO_TARGET_DIR: join(scratch, "target")
      },
      encoding: "utf8"
    });
    assert.equal(
      result.status,
      0,
      `tauri bundle failed (${result.status}):\n${result.stdout}\n${result.stderr}`
    );

    const desktopEntry = findGeneratedDesktopFile(
      join(scratch, "target/release/bundle/deb"),
      productName
    );
    const schemes = rawConfig.plugins?.["deep-link"]?.desktop?.schemes ?? [];
    return { binaryName, desktopEntry, schemes };
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

export function assertShippedDesktopEntry(contents, { binaryName, schemes = [] }) {
  const lines = contents.split(/\r?\n/);
  const execLine = lines.find((line) => line.startsWith("Exec="));
  assert.ok(execLine, `expected an Exec= line in:\n${contents}`);
  assert.match(
    execLine,
    new RegExp(`^Exec=${binaryName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} %U$`),
    `expected Exec= to end with %U, got: ${execLine}`
  );
  assert.ok(
    lines.includes(`StartupWMClass=${binaryName}`),
    `expected StartupWMClass=${binaryName} in:\n${contents}`
  );
  if (schemes.length > 0) {
    const mimeLine = lines.find((line) => line.startsWith("MimeType="));
    assert.ok(mimeLine, `expected MimeType= line in:\n${contents}`);
    for (const scheme of schemes) {
      assert.ok(
        mimeLine.includes(`x-scheme-handler/${scheme}`),
        `expected x-scheme-handler/${scheme} in ${mimeLine}`
      );
    }
  }
}

test("assertShippedDesktopEntry rejects the removed %u template", () => {
  assert.throws(
    () =>
      assertShippedDesktopEntry(
        "[Desktop Entry]\nExec=koushi-desktop %u\nStartupWMClass=koushi-desktop\n",
        { binaryName: "koushi-desktop" }
      ),
    /%U/
  );
});

for (const format of ["deb", "rpm"]) {
  test(
    `shipped Linux ${format} desktop entry passes %U and StartupWMClass`,
    { skip: process.platform !== "linux" && "Linux bundle test requires Linux" },
    () => {
      const { binaryName, desktopEntry, schemes } = renderShippedDesktopEntry(format);
      assertShippedDesktopEntry(desktopEntry, { binaryName, schemes });
    }
  );
}
