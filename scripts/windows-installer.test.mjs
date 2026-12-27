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


test("the native Windows installer reads an existing folder from the uninstall entry", () => {
  assert.doesNotMatch(template, /InstallDirRegKey/);
  assert.match(template, /Function StripQuotes[\s\S]*?StrCpy \$R2 \$R0 1\s+StrCmp \$R2 '"'/);
  assert.match(
    template,
    /ReadRegStr \$R0 HKCU "\$\{UNINSTALL_KEY\}" "InstallLocation"\s+StrCmp \$R0 "" read_uninstall_string\s+Call StripQuotes/
  );
  assert.match(
    template,
    /ReadRegStr \$R1 HKCU "\$\{UNINSTALL_KEY\}" "UninstallString"[\s\S]*?StrCpy \$R0 \$R1\s+Call StripQuotes\s+\$\{GetParent\} \$R0 \$R0/
  );
  // /UPDATE overrides /D=, which NSIS reads even after /ARGS.
  assert.match(
    template,
    /StrCmp \$IsUpdate "1" 0 check_existing_dir[\s\S]*?StrCpy \$INSTDIR \$R0/
  );
});

test("the native Windows installer stops Koushi cleanly before replacing or deleting files", () => {
  const firstFile = template.indexOf("File /oname=koushi-desktop.exe");
  const stopCall = template.indexOf("Call StopRunningKoushi");
  assert.ok(stopCall !== -1 && stopCall < firstFile, "stop before first File");
  for (const image of ["koushi-desktop.exe", "koushi-mcp.exe", "koushi.exe"]) {
    assert.ok(template.includes(`"${image}"`), `missing process check for ${image}`);
  }
  assert.match(template, /Exec '"\$INSTDIR\\koushi-desktop\.exe" --quit'/);
  assert.doesNotMatch(template, /ExecWait[^\n]*--quit/);
  const askQuit = template.slice(
    template.indexOf("Function ${prefix}AskKoushiToQuit"),
    template.indexOf("Function ${prefix}StopRunningKoushi")
  );
  assert.match(
    askQuit,
    /StrCpy \$R0 "koushi-desktop\.exe"\s+Call \$\{prefix\}ProcessRunning\s+StrCmp \$R1 "1" 0 ask_close[\s\S]*?Exec '"\$INSTDIR\\koushi-desktop\.exe" --quit'/
  );
  assert.match(askQuit, /StrCpy \$R4 "0"\s+wait_quit:/);
  const graceful = template.indexOf("taskkill.exe /IM koushi-desktop.exe");
  const forced = template.indexOf("taskkill.exe /F /IM koushi-desktop.exe");
  assert.ok(graceful !== -1 && forced !== -1 && graceful < forced, "graceful before force");
  assert.doesNotMatch(template, /taskkill\.exe[^\n]* \/T\b/, "never kill Koushi's children");
  assert.match(
    template,
    /ReadEnvStr \$R5 USERNAME\s+nsExec::ExecToStack '\$SYSDIR\\tasklist\.exe \/FI "IMAGENAME eq \$R0" \/FI "USERNAME eq \$R5" \/FO CSV \/NH'/
  );
  assert.match(
    template,
    /taskkill\.exe \/F \/IM koushi-desktop\.exe \/FI "USERNAME eq \$R5"/
  );

  for (const file of ["koushi-desktop.exe", "koushi-mcp.exe", "koushi.exe"]) {
    assert.match(
      template,
      new RegExp(`ClearErrors\\s+File /oname=${file.replace(".", "\\.")}[\\s\\S]*?IfErrors install_failed`)
    );
  }
  const installFailed = template.indexOf("install_failed:");
  const firstRegistryWrite = template.indexOf(
    'WriteRegStr HKCU "Software\\Koushi\\Koushi" "InstallDir"'
  );
  assert.ok(installFailed !== -1 && installFailed < firstRegistryWrite);
  assert.match(template, /SetErrorLevel 1\s+Abort/);

  const unStop = template.indexOf("Call un.StopRunningKoushi");
  const unDelete = template.indexOf('Delete "$INSTDIR\\koushi-desktop.exe"');
  assert.ok(unStop !== -1 && unStop < unDelete, "stop before uninstall Delete");
  assert.match(template, /Delete "\$INSTDIR\\koushi-desktop\.exe"[\s\S]*?IfErrors uninstall_failed/);
  const uninstallJump = template.indexOf("IfErrors uninstall_failed");
  const removeSchemes = template.indexOf("Call un.RemoveSchemes");
  assert.ok(uninstallJump !== -1 && uninstallJump < removeSchemes);
  assert.ok(template.includes("uninstall_failed:"));
});

test("the native Windows installer does not launch twice after an interactive /R", () => {
  const welcome = template.indexOf("!insertmacro MUI_PAGE_WELCOME");
  assert.ok(template.indexOf("!define MUI_ICON") < welcome);
  assert.ok(template.indexOf("!define MUI_UNICON") < welcome);
  assert.match(
    template,
    /Function \.onInstSuccess[\s\S]*StrCmp \$IsSilent "1" 0 done[\s\S]*StrCmp \$RestartApp "1" 0 done/
  );
});

test("the native Windows installer does not require WebView2", () => {
  assert.doesNotMatch(template, /WebView2/i);
});

test("the installer version is numeric for VIProductVersion", () => {
  assert.equal(numericVersion("0.43.0-beta.5"), "0.43.0.5");
  assert.equal(numericVersion("0.43.0"), "0.43.0.0");
  assert.equal(numericVersion("1.2.3-rc.12"), "1.2.3.12");
  assert.throws(() => numericVersion("not-a-version"), /not a release version/);
});
