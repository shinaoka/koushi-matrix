import { execFileSync,spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe,expect,test } from "vitest";

import { gitTrackedFiles,repoRoot,runScript } from "./releaseTestSupport";

describe("desktop release scripts", () => {
  test.each([false, true])("macOS build wires the updater key into Tauri config (signed=%s)", (signed) => {
    const environment = { ...process.env };
    delete environment.KOUSHI_UPDATER_PUBLIC_KEY;
    delete environment.TAURI_SIGNING_PRIVATE_KEY;
    delete environment.TAURI_SIGNING_PRIVATE_KEY_PASSWORD;
    if (signed) {
      environment.KOUSHI_UPDATER_PUBLIC_KEY = "synthetic-public-key";
      environment.TAURI_SIGNING_PRIVATE_KEY = "synthetic-private-key";
      environment.TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "synthetic-password";
    }
    const result = spawnSync(process.execPath, [
      "scripts/desktop-build-dmg.mjs", "--print-command", ...(signed ? ["--signed"] : [])
    ], { cwd: repoRoot, encoding: "utf8", env: environment });
    expect(result.status).toBe(0);
    const config = JSON.parse(result.stdout.match(/--config (.+)/)?.[1] ?? "null");
    expect(config.bundle.createUpdaterArtifacts).toBe(signed);
    expect(config.plugins?.updater?.pubkey).toBe(signed ? "synthetic-public-key" : undefined);
    expect(result.stdout).not.toContain("synthetic-private-key");
    expect(result.stdout).not.toContain("synthetic-password");
  });

  test.each([undefined, "aarch64-apple-darwin", "x86_64-apple-darwin"])(
    "macOS build requests an updater-enabled app bundle alongside the DMG (%s)",
    (target) => {
      const args = ["--print-command"];
      if (target) args.push("--target", target);
      const output = runScript("scripts/desktop-build-dmg.mjs", args);
      const bundles = output.match(/--bundles (\S+)/)?.[1].split(",");

      expect(bundles).toEqual(["app", "dmg"]);
      if (target) expect(output).toContain(`--target ${target}`);
    }
  );

  test("Windows build entry point exposes the split signing stages", () => {
    const buildOnly = runScript("scripts/desktop-build-windows.mjs", ["--print-command", "--build-only"]);
    expect(buildOnly).toContain("tauri -- build --no-bundle");
    expect(buildOnly).toContain("--target x86_64-pc-windows-msvc");

    const bundleOnly = runScript("scripts/desktop-build-windows.mjs", [
      "--print-command", "--bundle-only", "--signed-input"
    ]);
    expect(bundleOnly).toContain("tauri -- bundle --bundles nsis --no-binary-patching");

    const trial = runScript("scripts/desktop-build-windows.mjs", ["--print-command"]);
    expect(trial).toContain("tauri -- build --bundles nsis");
    expect(trial).not.toContain("--no-binary-patching");
  });

  test.each([
    ["scripts/desktop-build-dmg.mjs", []],
    ["scripts/desktop-build-dmg.mjs", ["--target", "aarch64-apple-darwin"]],
    ["scripts/desktop-build-linux.mjs", []],
    ["scripts/desktop-build-windows.mjs", []],
    ["scripts/desktop-build-windows.mjs", ["--build-only"]],
    ["scripts/desktop-build-windows.mjs", ["--bundle-only", "--signed-input"]]
  ])("%s %j bundles the MCP launcher and CLI (#1651)", (script, extra) => {
    const output = runScript(script, ["--print-command", ...extra]);
    const config = JSON.parse(output.match(/--config (\{.+\})/)?.[1] ?? "null");
    expect(config.bundle.externalBin).toEqual(["binaries/koushi-mcp", "binaries/koushi"]);
  });

  test("the launcher is never listed in tauri.conf.json, so plain cargo builds need no staged file", () => {
    const tauriConfig = JSON.parse(
      readFileSync(new URL("../../../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url), "utf8")
    );
    expect(tauriConfig.bundle.externalBin).toBeUndefined();
  });

  test("Windows release preparation uses a Tauri CLI that supports no-binary-patching", () => {
    const packageJson = JSON.parse(
      readFileSync(new URL("../../../../apps/desktop/package.json", import.meta.url), "utf8")
    );
    const version = packageJson.devDependencies["@tauri-apps/cli"].replace(/^\^/, "");
    const [major, minor] = version.split(".").map(Number);
    expect(major).toBe(2);
    expect(minor).toBeGreaterThanOrEqual(12);
  });

  test("Authenticode verification script fails closed on missing signatures", () => {
    const script = readFileSync(
      new URL("../../../../scripts/verify-authenticode.ps1", import.meta.url),
      "utf8"
    );
    expect(script).toContain("Get-AuthenticodeSignature");
    expect(script).toContain("SignatureStatus]::Valid");
    expect(script).toContain("No signer certificate");
    expect(script).toContain("Get-FileHash -Algorithm SHA256");
  });

  test("tracked text artifacts contain no previous branding residue", () => {
    const oldLatinBrand = "Ru" + "ri";
    const oldLowerBrand = oldLatinBrand.toLowerCase();
    const oldJapaneseBrand = "瑠" + "璃";
    const pattern = new RegExp(`${oldLatinBrand}|${oldLowerBrand}|${oldJapaneseBrand}`);
    const binaryExtensions = new Set([
      ".png",
      ".jpg",
      ".jpeg",
      ".gif",
      ".webp",
      ".ico",
      ".icns",
      ".woff",
      ".woff2",
      ".ttf",
      ".otf",
      ".zst"
    ]);
    // Files that intentionally mention prior branding for documentation/history.
    const intentionalPreviousBrandReferences = new Set(["README.md"]);
    const findings: string[] = [];

    for (const file of gitTrackedFiles()) {
      const extension = file.includes(".") ? file.slice(file.lastIndexOf(".")).toLowerCase() : "";
      if (binaryExtensions.has(extension)) {
        continue;
      }
      if (intentionalPreviousBrandReferences.has(file)) {
        continue;
      }
      let contents: string;
      try {
        contents = readFileSync(new URL(`../../../../${file}`, import.meta.url), "utf8");
      } catch {
        continue;
      }
      if (pattern.test(contents)) {
        findings.push(file);
      }
    }

    expect(findings).toEqual([]);
  });

  test("release preflight validates installer and signing preparation", () => {
    const output = runScript("scripts/desktop-release-preflight.mjs", ["--check-config"]);
    const tauriConfig = JSON.parse(
      readFileSync(
        new URL("../../../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url),
        "utf8"
      )
    );

    expect(output).toContain("bundle.active");
    expect(output).toContain("dmg");
    expect(output).toContain("msi");
    expect(output).toContain("nsis");
    expect(output).toContain("macOS.hardenedRuntime");
    expect(output).toContain("macOS.createUpdaterArtifacts");
    expect(output).toContain("macOS.updater.endpoint");
    expect(output).toContain("windows.signCommand");
    expect(output).toContain("windows.wix.upgradeCode");
    expect(output).toContain("windows.minimumWebview2Version");
    expect(tauriConfig.bundle.windows.minimumWebview2Version).toBe("155.0.4283.45");
    expect(output).toContain("security.assetProtocol.enable");
    expect(output).toContain("security.assetProtocol.scope.noBroadAppdata");
    expect(output).toContain("security.assetProtocol.scope.mediaDownloads");
    expect(output).toContain("security.csp.img-src.koushiThumbnail");
    expect(output).toContain("security.csp.img-src.koushiMedia");
    expect(output).toContain("security.csp.media-src:");
    expect(output).toContain("security.csp.media-src.windowsOrigin");
    expect(output).toContain("security.devCsp.media-src:");
    expect(output).toContain("security.devCsp.media-src.windowsOrigin");
    expect(output).toContain("security.csp.worker-src:");
    expect(output).toContain("security.devCsp.worker-src:");
  });

  // #2096 stage 2: the pdf.js worker is a blob: worker, which `default-src 'none'`
  // blocks. A release must fail if the directive is dropped from either CSP.
  test.each(["csp", "devCsp"] as const)(
    "release preflight fails when %s drops worker-src",
    (key) => {
      const root = mkdtempSync(join(tmpdir(), "koushi-preflight-csp-"));
      try {
        mkdirSync(join(root, "scripts"), { recursive: true });
        mkdirSync(join(root, "apps/desktop/src-tauri"), { recursive: true });
        writeFileSync(
          join(root, "scripts/desktop-release-preflight.mjs"),
          readFileSync(join(repoRoot, "scripts/desktop-release-preflight.mjs"))
        );
        writeFileSync(
          join(root, "scripts/desktop-updater-config.mjs"),
          readFileSync(join(repoRoot, "scripts/desktop-updater-config.mjs"))
        );
        for (const file of [
          "apps/desktop/package.json",
          "apps/desktop/src-tauri/tauri.macos.conf.json"
        ]) {
          writeFileSync(join(root, file), readFileSync(join(repoRoot, file)));
        }
        const config = JSON.parse(
          readFileSync(join(repoRoot, "apps/desktop/src-tauri/tauri.conf.json"), "utf8")
        );
        config.app.security[key] = String(config.app.security[key]).replace(
          /worker-src [^;]*;\s*/,
          ""
        );
        writeFileSync(
          join(root, "apps/desktop/src-tauri/tauri.conf.json"),
          JSON.stringify(config)
        );
        const result = spawnSync(
          process.execPath,
          [join(root, "scripts/desktop-release-preflight.mjs"), "--check-config"],
          { cwd: root, encoding: "utf8" }
        );
        expect(result.status).not.toBe(0);
        expect(`${result.stdout}${result.stderr}`).toContain(`security.${key}.worker-src`);
      } finally {
        rmSync(root, { recursive: true, force: true });
      }
    }
  );

  test("macOS signing preflight requires Apple credentials without Windows credentials", () => {
    const script = "scripts/desktop-release-preflight.mjs";
    const packageJson = JSON.parse(
      readFileSync(new URL("../../../../apps/desktop/package.json", import.meta.url), "utf8")
    );
    expect(packageJson.scripts["release:preflight:macos-signing"]).toBe(
      "node ../../scripts/desktop-release-preflight.mjs --macos-signing"
    );
    expect(packageJson.scripts["release:preflight:windows-updater"]).toBe(
      "node ../../scripts/desktop-release-preflight.mjs --windows-updater"
    );
    const missingEnvironment = { ...process.env };
    delete missingEnvironment.APPLE_SIGNING_IDENTITY;
    delete missingEnvironment.APPLE_ID;
    delete missingEnvironment.APPLE_PASSWORD;
    delete missingEnvironment.APPLE_TEAM_ID;
    delete missingEnvironment.KOUSHI_UPDATER_PUBLIC_KEY;
    delete missingEnvironment.KOUSHI_UPDATER_PUBLIC_KEY_SHA256;
    delete missingEnvironment.TAURI_SIGNING_PRIVATE_KEY;
    delete missingEnvironment.TAURI_SIGNING_PRIVATE_KEY_PASSWORD;
    delete missingEnvironment.WINDOWS_CERTIFICATE_THUMBPRINT;
    delete missingEnvironment.WINDOWS_SIGN_COMMAND;

    const missing = spawnSync(process.execPath, [script, "--macos-signing"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: missingEnvironment,
    });
    expect(missing.status).toBe(1);
    expect(missing.stderr).toContain("env.APPLE_SIGNING_IDENTITY");
    expect(missing.stderr).toContain("env.appleNotarization");
    expect(missing.stderr).toContain("env.KOUSHI_UPDATER_PUBLIC_KEY");
    expect(missing.stderr).toContain("env.TAURI_SIGNING_PRIVATE_KEY");
    expect(missing.stderr).toContain("updater.pubkey.fingerprint");

    const syntheticPubkeyFingerprint = createHash("sha256")
      .update("synthetic-public-key", "utf8")
      .digest("hex");
    const configured = spawnSync(process.execPath, [script, "--macos-signing"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...missingEnvironment,
        APPLE_SIGNING_IDENTITY: "Developer ID Application: Synthetic",
        APPLE_ID: "synthetic@example.invalid",
        APPLE_PASSWORD: "synthetic-app-password",
        APPLE_TEAM_ID: "SYNTHETIC",
        KOUSHI_UPDATER_PUBLIC_KEY: "synthetic-public-key",
        KOUSHI_UPDATER_PUBLIC_KEY_SHA256: syntheticPubkeyFingerprint,
        TAURI_SIGNING_PRIVATE_KEY: "synthetic-private-key",
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "synthetic-password",
      },
    });
    expect(configured.status).toBe(0);
    expect(configured.stdout).toContain("ok env.APPLE_SIGNING_IDENTITY");
    expect(configured.stdout).toContain("ok env.appleNotarization");
    expect(configured.stdout).toContain("ok updater.pubkey.fingerprint");
    expect(configured.stderr).not.toContain("env.windowsSigning");
  });

  test("macOS signing preflight accepts an App Store Connect API key file", () => {
    const temporaryDirectory = mkdtempSync(join(tmpdir(), "koushi-notary-preflight-"));
    const apiKeyPath = join(temporaryDirectory, "AuthKey_SYNTHETIC.p8");
    writeFileSync(apiKeyPath, "synthetic-not-a-real-private-key", { mode: 0o600 });
    try {
      const result = spawnSync(
        process.execPath,
        ["scripts/desktop-release-preflight.mjs", "--macos-signing"],
        {
          cwd: repoRoot,
          encoding: "utf8",
          env: {
            ...process.env,
            APPLE_SIGNING_IDENTITY: "Developer ID Application: Synthetic",
            APPLE_API_ISSUER: "synthetic-issuer",
            APPLE_API_KEY: "SYNTHETIC",
            APPLE_API_KEY_PATH: apiKeyPath,
            KOUSHI_UPDATER_PUBLIC_KEY: "synthetic-public-key",
            KOUSHI_UPDATER_PUBLIC_KEY_SHA256: createHash("sha256")
              .update("synthetic-public-key", "utf8")
              .digest("hex"),
            TAURI_SIGNING_PRIVATE_KEY: "synthetic-private-key",
            TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "synthetic-password",
          },
        }
      );
      expect(result.status).toBe(0);
      expect(result.stdout).toContain("ok env.appleNotarization");
    } finally {
      rmSync(temporaryDirectory, { recursive: true, force: true });
    }
  });

  test("release version validator requires one changed SemVer across every manifest", () => {
    const temporaryDirectory = mkdtempSync(join(tmpdir(), "koushi-release-version-"));
    const desktopDirectory = join(temporaryDirectory, "apps", "desktop");
    const tauriDirectory = join(desktopDirectory, "src-tauri");
    mkdirSync(tauriDirectory, { recursive: true });
    const writeVersions = (
      packageVersion: string,
      tauriVersion: string,
      cargoVersion: string,
      // The workspace lockfile is the fourth synchronized version file (#955).
      lockVersion: string = cargoVersion
    ) => {
      writeFileSync(
        join(desktopDirectory, "package.json"),
        JSON.stringify({ version: packageVersion })
      );
      // The npm lockfile root is synchronized as well (#1137).
      writeFileSync(
        join(desktopDirectory, "package-lock.json"),
        JSON.stringify({ version: packageVersion, packages: { "": { version: packageVersion } } })
      );
      writeFileSync(
        join(tauriDirectory, "tauri.conf.json"),
        JSON.stringify({ version: tauriVersion })
      );
      writeFileSync(
        join(tauriDirectory, "Cargo.toml"),
        `[package]\nname = "fixture"\nversion = "${cargoVersion}"\n`
      );
      writeFileSync(
        join(temporaryDirectory, "Cargo.lock"),
        `version = 4\n\n[[package]]\nname = "koushi-desktop"\nversion = "${lockVersion}"\n`
      );
    };
    writeVersions("1.2.2", "1.2.2", "1.2.2");
    try {
      execFileSync("git", ["init", "-q"], { cwd: temporaryDirectory });
      execFileSync("git", ["config", "user.email", "release-test@example.invalid"], {
        cwd: temporaryDirectory
      });
      execFileSync("git", ["config", "user.name", "Koushi release test"], {
        cwd: temporaryDirectory
      });
      execFileSync("git", ["add", "."], { cwd: temporaryDirectory });
      execFileSync("git", ["commit", "-qm", "fixture release"], { cwd: temporaryDirectory });
      const previousSha = execFileSync("git", ["rev-parse", "HEAD"], {
        cwd: temporaryDirectory,
        encoding: "utf8"
      }).trim();

      const unchanged = spawnSync(
        process.execPath,
        [
          "scripts/desktop-release-version.mjs",
          "--root",
          temporaryDirectory,
          "--before",
          previousSha
        ],
        { cwd: repoRoot, encoding: "utf8" }
      );
      expect(unchanged.status).toBe(0);
      expect(unchanged.stdout).toContain("proceed=false");
      expect(unchanged.stderr).toContain("release version unchanged: 1.2.2");

      writeVersions("1.2.1", "1.2.1", "1.2.1");
      const decreased = spawnSync(
        process.execPath,
        [
          "scripts/desktop-release-version.mjs",
          "--root",
          temporaryDirectory,
          "--before",
          previousSha
        ],
        { cwd: repoRoot, encoding: "utf8" }
      );
      expect(decreased.status).toBe(1);
      expect(decreased.stderr).toContain("release version must increase: 1.2.2 -> 1.2.1");

      writeVersions("1.2.3", "1.2.3", "1.2.4");
      const mismatch = spawnSync(
        process.execPath,
        ["scripts/desktop-release-version.mjs", "--root", temporaryDirectory],
        { cwd: repoRoot, encoding: "utf8" }
      );
      expect(mismatch.status).toBe(1);
      expect(mismatch.stderr).toContain("release versions do not match");

      // A release that bumped the three manifests but left Cargo.lock behind is
      // what shipped v0.11.1 and leaked its bump into an unrelated PR (#955).
      writeVersions("1.2.3", "1.2.3", "1.2.3", "1.2.2");
      const staleLock = spawnSync(
        process.execPath,
        ["scripts/desktop-release-version.mjs", "--root", temporaryDirectory],
        { cwd: repoRoot, encoding: "utf8" }
      );
      expect(staleLock.status).toBe(1);
      expect(staleLock.stderr).toContain("lock=1.2.2");
      expect(staleLock.stderr).toContain("refresh Cargo.lock");

      writeVersions("1.2.3", "1.2.3", "1.2.3");
      const consistent = spawnSync(
        process.execPath,
        [
          "scripts/desktop-release-version.mjs",
          "--root",
          temporaryDirectory,
          "--before",
          previousSha
        ],
        { cwd: repoRoot, encoding: "utf8" }
      );
      expect(consistent.status).toBe(0);
      expect(consistent.stdout).toContain("version=1.2.3");
      expect(consistent.stdout).toContain("tag=v1.2.3");
      expect(consistent.stdout).toContain("proceed=true");
    } finally {
      rmSync(temporaryDirectory, { recursive: true, force: true });
    }
  });

  test("desktop release workflow publishes fixed-name assets only after supported platforms pass", () => {
    const workflow = readFileSync(
      new URL("../../../../.github/workflows/release-desktop.yml", import.meta.url),
      "utf8"
    );

    for (const token of [
      "paths:",
      "scripts/desktop-release-version.mjs",
      "environment: release-macos",
      "environment: release-windows",
      "APPLE_API_PRIVATE_KEY",
      "npm --prefix apps/desktop audit --package-lock-only --omit=dev --audit-level=high",
      "codesign --verify --deep --strict",
      "xcrun notarytool submit",
      "xcrun stapler staple",
      "xcrun stapler validate",
      "hdiutil attach",
      "spctl --assess",
      "Koushi-macos-arm64.dmg",
      "KOUSHI_UPDATER_PUBLIC_KEY",
      "KOUSHI_UPDATER_PUBLIC_KEY_SHA256",
      "TAURI_SIGNING_PRIVATE_KEY",
      "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
      "--windows-updater --github-output",
      "--verify-matching-fingerprints",
      "Koushi-macos-arm64.app.tar.gz.sig",
      "scripts/desktop-updater-manifest.mjs",
      "latest.json",
      "Koushi-windows-x64-unsigned.exe",
      "build:linux",
      "Koushi-linux-x64.AppImage",
      "Koushi-linux-x64.deb",
      "Koushi-linux-x64.rpm",
      "Koushi-linux-x64-pacman.tar.gz",
      "Koushi-linux-x64.PKGBUILD",
      "Koushi-linux-x64.SRCINFO",
      "[System.IO.File]::WriteAllText",
      "gh release create",
      "--draft",
      "gh release edit",
      "--draft=false",
    ]) {
      expect(workflow).toContain(token);
    }
    for (const retiredIntelToken of [
      "macos-15-intel",
      "x86_64-apple-darwin",
      "Koushi-macos-x64.dmg",
    ]) {
      expect(workflow).not.toContain(retiredIntelToken);
    }
    expect(workflow).not.toContain('Set-Content -Path "release-assets/$asset.sha256"');
    expect(workflow).not.toContain("--disposable-updater-key");
    expect(workflow).toMatch(
      /publish-release:[\s\S]*needs:\s*\[prepare, build-macos, build-windows, build-linux\]/
    );

    // A stable maintenance release is an explicit dispatch on stable/v0.42,
    // never a push; experimental stays pre-release-only.
    expect(workflow).toContain("push:\n    branches: [main]");
    expect(workflow).toContain(
      "inputs.release_branch == 'experimental' &&\n" +
        "       github.ref == 'refs/heads/experimental')"
    );
    expect(workflow).toContain(
      "inputs.release_branch == 'stable/v0.42' &&\n" +
        "       github.ref == 'refs/heads/stable/v0.42')"
    );
    expect(workflow).toMatch(
      /Refuse an ordinary release from an unsupported branch\n[\s\S]*?github\.ref != 'refs\/heads\/stable\/v0\.42'/
    );
  });

  test("desktop release dispatch only runs prepare for the matching branch", () => {
    const workflow = readFileSync(
      new URL("../../../../.github/workflows/release-desktop.yml", import.meta.url),
      "utf8"
    );

    function blockScalar(block: string, header: string): string {
      const lines = block.split("\n");
      const start = lines.findIndex((line) => line.trim() === header);
      expect(start).toBeGreaterThanOrEqual(0);
      const indent = lines[start].match(/^\s*/)?.[0].length ?? 0;
      let end = start + 1;
      while (end < lines.length) {
        const line = lines[end];
        const lineIndent = line.match(/^\s*/)?.[0].length ?? 0;
        if (line.trim() !== "" && lineIndent <= indent) break;
        end += 1;
      }
      return lines.slice(start + 1, end).join("\n");
    }

    function foldedScalar(block: string, header: string): string {
      return blockScalar(block, header)
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean)
        .join(" ");
    }

    function dedent(text: string): string {
      const lines = text.split("\n");
      const nonEmpty = lines.filter((line) => line.trim() !== "");
      const indent = Math.min(
        ...nonEmpty.map((line) => line.match(/^\s*/)?.[0].length ?? 0)
      );
      return lines.map((line) => line.slice(indent)).join("\n");
    }

    function evaluate(
      expression: string,
      github: { ref: string; event_name: string },
      inputs: { release_branch: string },
      steps: { version: { outputs: { proceed: string } } }
    ): boolean {
      return Boolean(
        new Function("github", "inputs", "steps", `return (${expression});`)(
          github,
          inputs,
          steps
        )
      );
    }

    const prepareBlock = workflow.slice(
      workflow.indexOf("  prepare:\n"),
      workflow.indexOf("\n  build-macos:")
    );
    const prepareIf = foldedScalar(prepareBlock, "if: >-");
    const steps = { version: { outputs: { proceed: "true" } } };
    const prepareRuns = (ref: string, eventName: string, releaseBranch: string) =>
      evaluate(
        prepareIf,
        { ref, event_name: eventName },
        { release_branch: releaseBranch },
        steps
      );

    expect(prepareRuns("refs/heads/main", "push", "")).toBe(true);
    expect(prepareRuns("refs/heads/main", "workflow_dispatch", "")).toBe(true);
    expect(prepareRuns("refs/heads/main", "workflow_dispatch", "main")).toBe(true);
    expect(prepareRuns("refs/heads/main", "workflow_dispatch", "stable/v0.42")).toBe(false);
    expect(prepareRuns("refs/heads/main", "workflow_dispatch", "experimental")).toBe(false);
    expect(prepareRuns("refs/heads/stable/v0.42", "workflow_dispatch", "stable/v0.42")).toBe(true);
    expect(prepareRuns("refs/heads/stable/v0.42", "workflow_dispatch", "")).toBe(false);
    expect(prepareRuns("refs/heads/experimental", "workflow_dispatch", "experimental")).toBe(true);
    expect(prepareRuns("refs/heads/experimental", "workflow_dispatch", "")).toBe(false);

    const refusalStart = workflow.indexOf(
      "      - name: Refuse an ordinary release from an unsupported branch\n"
    );
    expect(refusalStart).toBeGreaterThanOrEqual(0);
    const nextStep = workflow.indexOf("\n      - name: ", refusalStart + 1);
    const refusalBlock = workflow.slice(
      refusalStart,
      nextStep === -1 ? undefined : nextStep
    );
    const refusalIf = foldedScalar(refusalBlock, "if: >-");
    const refusalRuns = (ref: string) =>
      evaluate(
        refusalIf,
        { ref, event_name: "workflow_dispatch" },
        { release_branch: "" },
        steps
      );
    expect(refusalRuns("refs/heads/main")).toBe(false);
    expect(refusalRuns("refs/heads/stable/v0.42")).toBe(false);
    expect(refusalRuns("refs/heads/feature/other")).toBe(true);

    const refusalScript = dedent(blockScalar(refusalBlock, "run: |"));
    const runRefusal = (prerelease: string) =>
      spawnSync("bash", ["-c", refusalScript], {
        encoding: "utf8",
        env: {
          ...process.env,
          GITHUB_REF: "refs/heads/feature/other",
          PRERELEASE: prerelease,
        },
      });
    expect(runRefusal("false").status).toBe(1);
    expect(runRefusal("true").status).toBe(0);
  });

  test("npm audits gate the runtime graph and only record the full graph (#1965)", () => {
    for (const workflowFile of ["release-desktop.yml", "build-windows.yml"]) {
      const workflow = readFileSync(
        new URL(`../../../../.github/workflows/${workflowFile}`, import.meta.url),
        "utf8"
      );

      expect(workflow).toContain(
        "name: npm audit (lockfile, runtime deps, before install)\n" +
          "        run: npm --prefix apps/desktop audit --package-lock-only --omit=dev --audit-level=high\n"
      );
      expect(workflow).toContain(
        "name: npm audit (full graph, advisory)\n" +
          "        id: npm-audit-full\n" +
          "        continue-on-error: true\n" +
          "        run: npm --prefix apps/desktop audit --audit-level=high\n"
      );
      expect(workflow).toContain("if: steps.npm-audit-full.outcome == 'failure'");
      expect(workflow).toContain(
        "name: npm audit (runtime deps only)\n" +
          "        run: npm --prefix apps/desktop audit --omit=dev --audit-level=high\n"
      );
      // The advisory text must stay shell-agnostic: the Windows jobs default to
      // pwsh, where `|| true` is not a working failure swallow.
      expect(workflow).not.toContain("audit --audit-level=high || true");
      expect(workflow).not.toContain("audit --package-lock-only --audit-level=high");
    }
  });

  test("desktop release workflow preserves trusted Rust build outputs across retries", () => {
    const workflow = readFileSync(
      new URL("../../../../.github/workflows/release-desktop.yml", import.meta.url),
      "utf8"
    );

    for (const token of [
      "Swatinem/rust-cache@e18b497796c12c097a38f9edb9d0641fb99eee32 # v2.9.1",
      "workspaces: . -> target",
      "cache-on-failure: true",
      "cache-all-crates: true",
      "cache-workspace-crates: true",
    ]) {
      expect(workflow.match(new RegExp(token.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g")))
        .toHaveLength(3);
    }
  });

  test("desktop release skill is shared by Codex, Claude Code, OpenCode, and Pi", () => {
    const sharedSkill = readFileSync(
      new URL("../../../../.agents/skills/koushi-release/SKILL.md", import.meta.url),
      "utf8"
    );
    const claudeSkill = readFileSync(
      new URL("../../../../.claude/skills/koushi-release/SKILL.md", import.meta.url),
      "utf8"
    );
    const openCodeSkill = readFileSync(
      new URL("../../../../.opencode/skills/koushi-release/SKILL.md", import.meta.url),
      "utf8"
    );
    const runbook = readFileSync(
      new URL("../../../../docs/releases/desktop-release.md", import.meta.url),
      "utf8"
    );

    expect(claudeSkill).toBe(sharedSkill);
    expect(openCodeSkill).toBe(sharedSkill);
    expect(sharedSkill).toContain("../../../docs/releases/desktop-release.md");
    for (const invocation of [
      "$koushi-release",
      "/koushi-release",
      "/skill:koushi-release"
    ]) {
      expect(runbook).toContain(invocation);
    }
    for (const manifest of [
      "apps/desktop/package.json",
      "apps/desktop/package-lock.json",
      "apps/desktop/src-tauri/tauri.conf.json",
      "apps/desktop/src-tauri/Cargo.toml"
    ]) {
      expect(runbook).toContain(manifest);
    }
  });

  test("manual QA script lists every Milestone 9 flow", () => {
    const output = runScript("scripts/desktop-manual-qa.mjs", ["--list"]);

    for (const flow of [
      "login",
      "restore",
      "recovery",
      "search",
      "edit",
      "redaction",
      "logout",
      "account switch",
      "shortcut parity",
      "right-panel behavior",
      "settings placement",
      "Space info/settings"
    ]) {
      expect(output).toContain(flow);
    }
  });

  test("mac GUI smoke script lists automated first-run checks", () => {
    const output = runScript("scripts/desktop-mac-gui-smoke.mjs", ["--list"]);

    for (const check of [
      "launch Tauri dev shell",
      "verify main window",
      "optional real login from stdin",
      "optional reusable QA profile for restored sync state",
      "optional synthetic send smoke message",
      "verify QA title panel token after shortcuts",
      "open Keyboard settings shortcut",
      "open Account settings shortcut",
      "capture private-data-free screenshots",
      "stop app process group"
    ]) {
      expect(output).toContain(check);
    }
  });

  test("mac GUI smoke script parses the QA panel token without launching the GUI", () => {
    const output = runScript("scripts/desktop-mac-gui-smoke.mjs", [
      "--qa-title-panel=koushi-desktop qa session=ready sync=running rooms=1 spaces=0 active_room=true timeline_subscribed=true timeline_items=1 errors=0 panel=keyboardSettings"
    ]);

    expect(output.trim()).toBe("keyboardSettings");
  });

  test("mac GUI smoke only skips panel checks while recovery owns the panel", () => {
    const readyRecoveryPanel = runScript("scripts/desktop-mac-gui-smoke.mjs", [
      "--qa-title-panel-ready=koushi-desktop qa session=ready sync=running rooms=1 spaces=0 active_room=true timeline_subscribed=true timeline_items=1 errors=0 panel=recovery",
      "--required-panel=keyboardSettings"
    ]);
    const recoveryPanel = runScript("scripts/desktop-mac-gui-smoke.mjs", [
      "--qa-title-panel-ready=koushi-desktop qa session=needsRecovery sync=running rooms=1 spaces=0 active_room=true timeline_subscribed=true timeline_items=1 errors=0 panel=recovery",
      "--required-panel=keyboardSettings"
    ]);
    const keyboardPanel = runScript("scripts/desktop-mac-gui-smoke.mjs", [
      "--qa-title-panel-ready=koushi-desktop qa session=ready sync=running rooms=1 spaces=0 active_room=true timeline_subscribed=true timeline_items=1 errors=0 panel=keyboardSettings",
      "--required-panel=keyboardSettings"
    ]);
    const erroredPanel = runScript("scripts/desktop-mac-gui-smoke.mjs", [
      "--qa-title-panel-ready=koushi-desktop qa session=ready sync=running rooms=1 spaces=0 active_room=true timeline_subscribed=true timeline_items=1 errors=1 panel=keyboardSettings",
      "--required-panel=keyboardSettings"
    ]);

    expect(readyRecoveryPanel.trim()).toBe("not-ready");
    expect(recoveryPanel.trim()).toBe("ready");
    expect(keyboardPanel.trim()).toBe("ready");
    expect(erroredPanel.trim()).toBe("not-ready");
  });

  test("release preflight validates mac GUI smoke entry", () => {
    const output = runScript("scripts/desktop-release-preflight.mjs", ["--check-config"]);

    expect(output).toContain("package.scripts.qa:mac-gui");
  });
});
