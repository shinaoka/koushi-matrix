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
  assert.match(template, /currentUser/);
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
    assert.ok(template.includes(`" ${option} "`), `missing ${option}`);
  }
  assert.match(template, /SetSilent silent/);
  assert.match(template, /Exec '"\$INSTDIR\\koushi-desktop\.exe" \$AppArgs'/);
});

test("the native Windows installer matches switches as whole tokens after the executable path", () => {
  assert.match(template, /!include "FileFunc\.nsh"/);
  assert.match(template, /\$\{GetParameters\}/);
  assert.doesNotMatch(template, /\$\{StrStr\}[^\n]*\$CMDLINE/);
  assert.match(template, /StrCpy \$SwitchLine " \$R\d+ "/);
  for (const option of ["/ARGS", "/UPDATE", "/R", "/S", "/P"]) {
    assert.ok(
      template.includes(`" ${option} "`),
      `missing whole-token match for ${option}`
    );
  }
  assert.match(template, /!define MUI_ICON "\$\{ICON\}"/);
  assert.match(template, /!define MUI_UNICON "\$\{ICON\}"/);
  assert.match(template, /VIAddVersionKey \/LANG=\$\{LANG_ENGLISH\} "ProductName"/);

  // Model of .onInit: GetParameters strips argv[0], padding matches whole
  // whitespace-delimited tokens, and /ARGS is removed before switches are read.
  const parse = (commandLine) => {
    const firstSpace = commandLine.indexOf(" ");
    const parameters = firstSpace === -1 ? "" : commandLine.slice(firstSpace + 1);
    const padded = ` ${parameters} `;
    let switches = padded;
    let appArgs = "";
    const argsAt = padded.toLowerCase().indexOf(" /args ");
    if (argsAt !== -1) {
      appArgs = padded.slice(argsAt + " /args ".length);
      if (appArgs.endsWith(" ")) appArgs = appArgs.slice(0, -1);
      appArgs = appArgs.replace(/^ +/, "");
      switches = `${padded.slice(0, argsAt)} `;
    }
    const has = (token) => switches.toLowerCase().includes(` ${token.toLowerCase()} `);
    return {
      update: has("/UPDATE"),
      restart: has("/R"),
      silent: has("/S") || has("/P"),
      appArgs,
    };
  };

  // A path containing /r, /s or /p is not read as installer switches.
  assert.deepEqual(parse("C:/r/s/p/runner/koushi-setup.exe"), {
    update: false,
    restart: false,
    silent: false,
    appArgs: "",
  });
  assert.deepEqual(parse("C:/r/s/p/runner/koushi-setup.exe /S"), {
    update: false,
    restart: false,
    silent: true,
    appArgs: "",
  });

  const answer = "com.github.shinaoka.koushi-matrix:/auth/callback?code=synthetic&state=/R";
  assert.deepEqual(
    parse(`C:/runner/koushi-setup.exe /UPDATE /R /ARGS "${answer}"`),
    { update: true, restart: true, silent: false, appArgs: `"${answer}"` }
  );

  // A trailing /ARGS with no app arguments still leaves the switches before it.
  assert.deepEqual(parse("C:/Koushi/koushi-setup.exe /R /ARGS"), {
    update: false,
    restart: true,
    silent: false,
    appArgs: "",
  });
  assert.deepEqual(parse("C:/Koushi/koushi-setup.exe /ARGS"), {
    update: false,
    restart: false,
    silent: false,
    appArgs: "",
  });
});

test("the installer version is numeric for VIProductVersion", () => {
  assert.equal(numericVersion("0.43.0-beta.5"), "0.43.0.5");
  assert.equal(numericVersion("0.43.0"), "0.43.0.0");
  assert.equal(numericVersion("1.2.3-rc.12"), "1.2.3.12");
  assert.throws(() => numericVersion("not-a-version"), /not a release version/);
});
