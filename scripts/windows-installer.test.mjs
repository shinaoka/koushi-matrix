import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { numericVersion } from "../spikes/gpui-client/scripts/release-windows.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const template = readFileSync(
  join(repoRoot, "spikes/gpui-client/scripts/windows-installer.nsi"),
  "utf8"
);
const tauriConfig = JSON.parse(
  readFileSync(join(repoRoot, "apps/desktop/src-tauri/tauri.conf.json"), "utf8")
);

test("the native Windows installer registers the Tauri client's URL schemes per user", () => {
  const schemes = tauriConfig.plugins?.["deep-link"]?.desktop?.schemes ?? [];
  assert.deepEqual(schemes, ["com.github.shinaoka.koushi-matrix", "koushi-desktop"]);
  assert.match(template, /RequestExecutionLevel user/);
  assert.match(template, /InstallDir "\$LOCALAPPDATA\\Koushi"/);
  assert.match(template, /installMode: "currentUser"|currentUser/);
  for (const scheme of schemes) {
    assert.ok(
      template.includes(`!define SCHEME_${scheme === "koushi-desktop" ? "DESKTOP" : "MATRIX"} "${scheme}"`),
      `missing scheme define for ${scheme}`
    );
  }
  const command = `'"$INSTDIR\\koushi-desktop.exe" "%1"'`;
  assert.ok(template.includes(`"URL Protocol" ""`));
  assert.ok(template.includes(`DefaultIcon" "" "$INSTDIR\\koushi-desktop.exe,0"`));
  // Each scheme gets the same registry shape and command as tauri-plugin-deep-link.
  assert.equal(template.split(command).length - 1, 2);
  assert.equal(template.split('"URL Protocol" ""').length - 1, 2);
  assert.equal(template.split(`DeleteRegKey HKCU "Software\\Classes\\\${SCHEME_`).length - 1, 2);
});

test("the native Windows installer takes the arguments the Tauri updater passes", () => {
  for (const option of ["/S", "/P", "/UPDATE", "/R", "/ARGS"]) {
    assert.ok(template.includes(`"${option}"`), `missing ${option}`);
  }
  assert.match(template, /SetSilent silent/);
  assert.match(template, /Exec '"\$INSTDIR\\koushi-desktop\.exe" \$AppArgs'/);
});

test("the installer version is numeric for VIProductVersion", () => {
  assert.equal(numericVersion("0.43.0-beta.5"), "0.43.0.5");
  assert.equal(numericVersion("0.43.0"), "0.43.0.0");
  assert.equal(numericVersion("1.2.3-rc.12"), "1.2.3.12");
  assert.throws(() => numericVersion("not-a-version"), /not a release version/);
});
