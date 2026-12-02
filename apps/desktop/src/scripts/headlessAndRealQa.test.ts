import { existsSync,readFileSync } from "node:fs";
import { describe,expect,test } from "vitest";

import { readLinuxProductionSource,runScript } from "./releaseTestSupport";

// #2250: every `runScript` below is a cold `node` spawn of a real runner script,
// not a mocked call, and on a loaded worker one spawn can take a large multiple
// of its idle time. The default 5 s vitest budget therefore made this file flaky
// whenever the machine was busy. The budget is set explicitly and generously,
// per case, instead of shrinking what the cases assert. There is no single shared
// spawn to hoist into a hook: each call pins a different argument vector (a
// distinct `--scenario`, `--list`, the bare usage text), so sharing one spawn
// would mean batching the arguments and losing per-name attribution.
const COLD_SPAWN_TIMEOUT_MS = 30_000;
// The admission sweep spawns the runner once per advertised scenario name (about
// 45 names on this tree), so it needs a budget proportional to that count and to
// a loaded run; it is still bounded so a hung spawn fails loudly.
const ADMISSION_SWEEP_TIMEOUT_MS = 120_000;

describe("desktop release scripts", () => {
  test("macOS Keychain Tier 2 workflow stays disabled while retaining the temporary-keychain recipe", () => {
    const workflowUrl = new URL(
      "../../../../.github/workflows/macos-keychain-tier2.yml",
      import.meta.url
    );
    const disabledWorkflowUrl = new URL(
      "../../../../.github/workflows.disabled/macos-keychain-tier2.yml",
      import.meta.url
    );

    expect(existsSync(workflowUrl)).toBe(false);
    expect(existsSync(disabledWorkflowUrl)).toBe(true);

    const workflow = readFileSync(disabledWorkflowUrl, "utf8");

    for (const token of [
      "workflow_dispatch:",
      "runs-on: macos-latest",
      "uses: actions/checkout@v6",
      "Prepare standalone key crate",
      'cp -R crates/koushi-key/. "$RUNNER_TEMP/koushi-key/"',
      'KOUSHI_MACOS_KEYCHAIN_QA: "1"',
      'cargo test --manifest-path "$RUNNER_TEMP/koushi-key/Cargo.toml" credential_backend_macos_temporary_keychain_round_trip_is_env_gated -- --nocapture',
      'cargo test --manifest-path "$RUNNER_TEMP/koushi-key/Cargo.toml" credential_backend'
    ]) {
      expect(workflow).toContain(token);
    }

    expect(workflow).not.toContain("KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR");
    expect(workflow).not.toContain("submodules:");
  });

  test("release preflight validates linux GUI smoke entry", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    const output = runScript("scripts/desktop-release-preflight.mjs", ["--check-config"]);

    expect(output).toContain("package.scripts.qa:linux-gui");
  });

  test("release preflight does not require retired real account QA", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    const output = runScript("scripts/desktop-release-preflight.mjs", ["--check-config"]);

    expect(output).not.toContain("package.scripts.qa:real-account");
  });

  test("qa token contract helper exposes token and private-data assertions", () => {
    const source = readFileSync(
      new URL("../../../../scripts/lib/qa-token-contract.mjs", import.meta.url),
      "utf8"
    );

    expect(source).toContain("export function tokensFromOutput");
    expect(source).toContain("export function assertRequiredTokens");
    expect(source).toContain("export function assertNoMatrixIdentifiers");
    expect(source).toContain("export function assertNoLocalPaths");
    expect(source).toContain("export function assertNoRawSdkErrors");
    expect(source).not.toContain("${match[1]}");
  });

  test("assertNoRawSdkErrors rejects raw SDK shapes without echoing payloads", async () => {
    const { assertNoRawSdkErrors } = await import(
      "../../../../scripts/lib/qa-token-contract.mjs"
    );
    const sentinel = "PRIVATE-SENTINEL-IDENTIFIER:example.invalid";
    const cases = [
      `warning: matrix_sdk::${sentinel}`,
      `matrix_sdk_base::${sentinel}`,
      `ruma::${sentinel}`,
      `reqwest::${sentinel}`,
      `hyper::${sentinel}`,
      `SdkError ${sentinel}`,
      `HttpError ${sentinel}`,
      `ClientApiError ${sentinel}`,
      `StoreError ${sentinel}`,
      `ServerError ${sentinel}`,
      `M_UNKNOWN ${sentinel}`
    ];
    for (const input of cases) {
      let message = "";
      try {
        assertNoRawSdkErrors(input, "test");
      } catch (error) {
        message = String((error as Error).message);
      }
      expect(message).toContain("raw SDK diagnostic leaked");
      // The rejection must never echo the source line/payload.
      expect(message).not.toContain(sentinel);
    }
    // Clean output passes.
    expect(() => assertNoRawSdkErrors("clean QA output", "test")).not.toThrow();
  });

  test("release preflight validates headless local QA entry", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    const output = runScript("scripts/desktop-release-preflight.mjs", ["--check-config"]);

    expect(output).toContain("package.scripts.qa:headless-local");
  });

  test("package scripts expose the headless basic QA aggregators", () => {
    const packageJson = JSON.parse(
      readFileSync(new URL("../../../../apps/desktop/package.json", import.meta.url), "utf8")
    );
    const localHeadlessCoreReleaseQa =
      "node ../../scripts/desktop-headless-local-qa.mjs --run --server=both --core --scenario=login_sync,directory,timeline_reconnect,send_queue --timeout-ms=600000 --cargo-profile=release";

    expect(packageJson.scripts?.["qa:headless-basic:local"]).toBe(localHeadlessCoreReleaseQa);
    expect(packageJson.scripts?.["qa:headless-basic:real"]).toBeUndefined();
    expect(packageJson.scripts?.["qa:real-account"]).toBeUndefined();
    expect(packageJson.scripts?.["qa:real-homeserver"]).toBeUndefined();
  });

  test.each(["scroll_back_cached_history", "thread_receipt_fresh_session"])(
    "headless local QA rejects the core-only scenario %s without --core",
    { timeout: COLD_SPAWN_TIMEOUT_MS },
    (scenario) => {
      // #2079: the runner skipped the SDK lane for this core-only scenario, ran no
      // Core scenario, and still exited 0. Admission has to fail before any server
      // is started, with the same wording as the other core-only scenarios.
      let failure: { message?: string; stderr?: Buffer | string } | null = null;
      let output = "";
      try {
        output = runScript("scripts/desktop-headless-local-qa.mjs", [
          "--run",
          `--scenario=${scenario}`
        ]);
      } catch (error) {
        failure = error as { message?: string; stderr?: Buffer | string };
      }

      expect(failure, `the runner accepted the scenario: ${output}`).not.toBeNull();
      const text = `${failure?.message ?? ""}\n${String(failure?.stderr ?? "")}`;
      expect(text).toContain(`--scenario=${scenario} requires --core because it validates Core state`);
      // It failed at admission, not after starting a homeserver and skipping it.
      expect(text).not.toContain("headless SDK QA skipped");
    }
  );

  // #2106: the runner advertised a scenario name in its usage text that no lane
  // accepted, and `--run --scenario=encryption_debug` skipped the SDK lane, ran
  // no Core stage, and exited 0. Every advertised name must either run or be
  // rejected at admission, so these cases pin admission on fixed arguments: the
  // `--cargo-profile=bogus` sentinel is rejected after all scenario admission,
  // so reaching it proves a name was accepted, and the whole set runs without a
  // homeserver, a toolchain, or a network.
  function admissionFailure(args: string[]): string {
    try {
      runScript("scripts/desktop-headless-local-qa.mjs", args);
    } catch (error) {
      const failure = error as { message?: string; stderr?: Buffer | string };
      return `${failure.message ?? ""}\n${String(failure.stderr ?? "")}`;
    }
    return "";
  }

  function assertAdmitted(scenario: string, extraArgs: string[] = []) {
    const text = admissionFailure([
      "--run",
      ...extraArgs,
      `--scenario=${scenario}`,
      "--cargo-profile=bogus"
    ]);
    expect(text, `${scenario} never reached the later argument checks`).toContain(
      "--cargo-profile must be dev, ci, or release"
    );
    expect(text).not.toContain("is not accepted by any headless QA lane");
    expect(text).not.toContain("requires --core");
  }

  test.each(["encryption_debug", "not_a_scenario"])(
    "headless local QA rejects the scenario name %s it cannot run",
    { timeout: COLD_SPAWN_TIMEOUT_MS },
    (scenario) => {
      for (const extraArgs of [[], ["--core"]]) {
        const text = admissionFailure(["--run", ...extraArgs, `--scenario=${scenario}`]);

        expect(text).toContain(
          `--scenario=${scenario} is not accepted by any headless QA lane`
        );
        // It failed at admission: no homeserver was started, nothing was skipped.
        expect(text).not.toContain("headless SDK QA skipped");
        expect(text).not.toContain("is not installed");
      }
    }
  );

  test("headless local QA admits every scenario name it advertises", { timeout: ADMISSION_SWEEP_TIMEOUT_MS }, async () => {
    // The same helper the runner uses, so the test cannot disagree with it about
    // which names the Core registry accepts.
    const { registeredScenarios } = (await import(
      "../../../../scripts/lib/headless-qa-lanes.mjs"
    )) as { registeredScenarios: (source: string) => string[] };
    const registered = new Set(
      registeredScenarios(
        readFileSync(
          new URL(
            "../../../../crates/koushi-qa/src/bin/headless_core_qa/registry.rs",
            import.meta.url
          ),
          "utf8"
        )
      )
    );
    const listed = runScript("scripts/desktop-headless-local-qa.mjs", ["--list"])
      .split("\n")
      .map((line) => /^scenario ([a-z0-9_]+)$/.exec(line.trim())?.[1])
      .filter((name) => name !== undefined);
    const usage = runScript("scripts/desktop-headless-local-qa.mjs");
    // The usage text lists `--scenario=a|b[,scenario...]`, so split the alternation
    // before the optional-repeat suffix.
    const usageList = /--scenario=([^ \]]+)/.exec(usage)?.[1] ?? "";
    const advertised = usageList.split("[")[0].split("|");

    expect(registered.size).toBeGreaterThan(0);
    expect(listed.length).toBeGreaterThan(0);
    expect(advertised.length).toBeGreaterThan(0);
    for (const name of new Set([...listed, ...advertised])) {
      // An advertised name must be a scenario a lane really runs, so the usage
      // text and `--list` cannot drift away from the Core registry again.
      if (name !== "all") expect(registered, `${name} is advertised`).toContain(name);
      // `--core` so the core-only names pass their own admission guard; nothing
      // beyond argument admission runs here.
      assertAdmitted(name, ["--core"]);
    }
  });

  test.each(["session_status", "timeline_stress", "scroll_back_cached_history"])(
    "headless local QA --core accepts the advertised scenario %s",
    { timeout: COLD_SPAWN_TIMEOUT_MS },
    (scenario) => {
      assertAdmitted(scenario, ["--core"]);
    }
  );

  test("headless local QA admits the cached-history scroll-back run with --core", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    // --fixture-run is rejected after the --core guards, so reaching that rejection
    // proves the scenario itself passed the --core guard without running a lane.
    let message = "";
    try {
      runScript("scripts/desktop-headless-local-qa.mjs", [
        "--run",
        "--core",
        "--scenario=scroll_back_cached_history",
        "--fixture-run=/nonexistent-scroll-back-fixture"
      ]);
    } catch (error) {
      message = String((error as Error).message);
    }

    expect(message).toContain("--fixture-run is currently supported only with --scenario=timeline_stress");
    expect(message).not.toContain("requires --core");
  });

  test("redact/edit convergence QA is registered with its closed token", () => {
    const registry = readFileSync(
      new URL("../../../../crates/koushi-qa/src/bin/headless_core_qa/registry.rs", import.meta.url),
      "utf8"
    );
    const runner = readFileSync(
      new URL("../../../../scripts/desktop-headless-local-qa.mjs", import.meta.url),
      "utf8"
    );
    const qaLanes = readFileSync(
      new URL("../../../../docs/agents/qa-lanes.md", import.meta.url),
      "utf8"
    );

    expect(registry).toContain("RedactEditConvergence");
    expect(registry).toContain('"redact_edit_convergence"');
    expect(runner).toContain("scenario redact_edit_convergence");
    expect(qaLanes).toContain("redact_edit_convergence=ok");
    expect(qaLanes).toContain("thread_summary_convergence=ok");
  });

  test("headless basic operations docs retire the real-server lane", () => {
    const docs = readFileSync(
      new URL("../../../../docs/qa/headless-basic-operations.md", import.meta.url),
      "utf8"
    );

    expect(docs).toContain("## matrix.org compatibility lane (retired)");
    expect(docs).not.toContain("qa:headless-basic:real");
  });

  test("headless basic operations docs list the Phase 11 local thread tokens", () => {
    const docs = readFileSync(
      new URL("../../../../docs/qa/headless-basic-operations.md", import.meta.url),
      "utf8"
    );

    for (const token of [
      "thread_hidden=ok",
      "thread_summary=ok",
      "thread_recv=ok",
      "thread_paginate=end_reached"
    ]) {
      expect(docs).toContain(token);
    }
    expect(docs).not.toContain("thread=ok");
  });

  test("package scripts expose the linux GUI smoke runner", () => {
    const packageJson = JSON.parse(
      readFileSync(new URL("../../../../apps/desktop/package.json", import.meta.url), "utf8")
    );

    expect(packageJson.scripts?.["qa:linux-gui"]).toBe(
      "node ../../scripts/desktop-linux-gui-qa.mjs --run"
    );
  });

  test("linux GUI smoke script lists the expected foundation checks", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    const output = runScript("scripts/desktop-linux-gui-qa.mjs", ["--list"]);

    for (const check of [
      "verify Xvfb virtual display",
      "verify tauri-driver and WebKitWebDriver",
      "verify debug Tauri build",
      "drive WebdriverIO session",
      "exercise real IPC and DOM smoke",
      "optional local homeserver login via FIFO",
      "clean process teardown"
    ]) {
      expect(output).toContain(check);
    }
  });

  test("linux GUI smoke lists the local-login and local-send scenarios", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    const output = runScript("scripts/desktop-linux-gui-qa.mjs", ["--list"]);

    for (const token of ["signed-out", "local-login", "local-send"]) {
      expect(output).toContain(token);
    }
  });

  test("linux GUI smoke lists the local basic-operation scenarios", { timeout: COLD_SPAWN_TIMEOUT_MS }, () => {
    const output = runScript("scripts/desktop-linux-gui-qa.mjs", ["--list"]);

    for (const token of [
      "scenario local-create-room",
      "scenario local-create-space",
      "scenario local-invites-dm",
      "scenario local-reply",
      "scenario local-media",
      "scenario local-room-tags",
      "scenario local-room-management",
      "scenario local-explore",
      "scenario local-message-actions",
      "scenario local-pins",
      "scenario local-composer",
      "scenario local-scheduled-send",
      "scenario local-timeline-navigation",
      "scenario local-alias",
      "scenario local-cjk",
      "scenario local-settings",
      "verify local-settings trust section"
    ]) {
      expect(output).toContain(token);
    }
  });

  test("linux GUI smoke supports the fast skip-build inner loop", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("--skip-build");
    expect(source).toContain("--app-binary");
    expect(source).toContain("async function ensureAppBinary(");
  });

  test("linux GUI smoke source emits the basic-operation success tokens", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("gui_local_create_room=ok");
    expect(source).toContain("gui_local_create_space=ok");
    expect(source).toContain("gui_local_invite_accept=ok");
    expect(source).toContain("gui_local_dm_start=ok");
    expect(source).toContain("gui_local_reply=ok");
    expect(source).toContain("gui_local_media=ok");
    expect(source).toContain("gui_local_room_tag_set=ok");
    expect(source).toContain("gui_local_room_tag_removed=ok");
    expect(source).toContain("gui_local_room_topic=ok");
    expect(source).toContain("gui_local_room_kick=ok");
    expect(source).toContain("gui_local_message_source=ok");
    expect(source).toContain("gui_local_message_forward=ok");
    expect(source).toContain("gui_local_hide_redacted=ok");
    expect(source).toContain("gui_local_mention=ok");
    expect(source).toContain("gui_local_markdown=ok");
    expect(source).toContain("gui_local_slash=ok");
    expect(source).toContain("gui_local_scheduled_create=ok");
    expect(source).toContain("gui_local_scheduled_reschedule=ok");
    expect(source).toContain("gui_local_scheduled_cancel=ok");
    expect(source).toContain("gui_local_settings=ok");
    expect(source).toContain("gui_local_trust_settings=ok");
  });

  test("linux GUI composer smoke drives real controls without IPC mocking", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("export async function runLocalComposerScenario()");
    expect(source).toContain('.composer-inline-editor[role="textbox"]');
    expect(source).not.toContain('textarea[aria-label="Message composer"]');
    expect(source).toContain("range.selectNodeContents(editor)");
    expect(source).toContain('editable.textContent ?? ""');
    expect(source).toContain("expected private-safe editable state");
    expect(source).not.toContain("waitForTextareaValue");
    expect(source).not.toContain("innerText");
    expect(source).not.toContain("setSelectionRange");
    expect(source).toContain('button[role="option"]');
    expect(source).toContain('button[aria-label="Bold"]');
    expect(source).toContain("Mention Helper");
    expect(source).toContain("sendRoomMessage(");
    expect(source).not.toContain("installTauriInvokeRecorder(");
  });

  test("linux GUI room-tag smoke drives context menu and Rust-owned section movement", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("export async function runLocalRoomTagsScenario()");
    expect(source).toContain('button[data-testid="room-item"]');
    expect(source).toContain('button[role="menuitem"]');
    expect(source).toContain("Add to Favourites");
    expect(source).toContain("Remove from Favourites");
    expect(source).toContain('data-room-section="favourites"');
    expect(source).toContain('data-room-section="rooms"');
    expect(source).toContain("waitForRoomInSection(");
    expect(source).not.toContain("installTauriInvokeRecorder(");
  });

  test("linux GUI room-management smoke drives Rust-owned settings and member state", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("export async function runLocalRoomManagementScenario()");
    expect(source).toContain('[data-setting-property="topic"] button[aria-label="Edit topic"]');
    expect(source).toContain('[data-setting-property="topic"] textarea[aria-label="Room topic"]');
    expect(source).toContain('[data-setting-property="topic"] button[aria-label="Save topic"]');
    expect(source).toContain(".settings-property-value");
    expect(source).toContain(".room-member-row");
    expect(source).toContain('button[data-action="kick"]');
    expect(source).toContain("waitForRoomManagementTopic(");
    expect(source).not.toContain("installTauriInvokeRecorder(");
  });

  test("linux GUI message-action smoke drives real action menu controls", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("export async function runLocalMessageActionsScenario()");
    expect(source).toContain("waitForLatestMessageActionButton(");
    expect(source).toContain('button[aria-label="Message actions"]');
    expect(source).toContain("View source");
    expect(source).toContain("Message source");
    expect(source).toContain("Forward");
    expect(source).toContain("Redact message");
    expect(source).toContain("Hide deleted messages");
    expect(source).toContain('.message[data-redacted="true"]');
    expect(source).toContain("QA Seed Room");
    expect(source).toContain("QA message action seed");
    expect(source).not.toContain("installTauriInvokeRecorder(");
  });

  test("linux GUI media smoke drives the hidden file input without a native dialog", () => {
    const source = readLinuxProductionSource();

    expect(source).toContain("setSyntheticFileInput(");
    expect(source).toContain("makeFileInputInteractable(");
    expect(source).toContain("dispatchFileInputChange(");
    expect(source).toContain("DataTransfer");
    expect(source).toContain(".message-media");
    expect(source).toContain("Download ${filename}");
    expect(source).not.toContain("verifyTauriInvokeRecorder(");
    expect(source).not.toContain("installTauriInvokeRecorder(");
  });

  test("headless basic operations docs mention the local create, reply, and media GUI scenarios", () => {
    const docs = readFileSync(
      new URL("../../../../docs/qa/headless-basic-operations.md", import.meta.url),
      "utf8"
    );

    expect(docs).toContain("--scenario=local-create-room");
    expect(docs).toContain("--scenario=local-create-space");
    expect(docs).toContain("--scenario=local-invites-dm");
    expect(docs).toContain("--scenario=local-reply");
    expect(docs).toContain("--scenario=local-media");
    expect(docs).toContain("--scenario=local-room-tags");
    expect(docs).toContain("--scenario=local-room-management");
    expect(docs).toContain("--scenario=local-explore");
    expect(docs).toContain("--scenario=local-message-actions");
    expect(docs).toContain("--scenario=local-pins");
    expect(docs).toContain("--scenario=local-composer");
    expect(docs).toContain("--scenario=local-scheduled-send");
    expect(docs).toContain("--scenario=local-timeline-navigation");
    expect(docs).toContain("--scenario=local-alias");
    expect(docs).toContain("--scenario=local-cjk");
    expect(docs).toContain("--scenario=local-settings");
    expect(docs).toContain("gui_local_create_room=ok");
    expect(docs).toContain("gui_local_invite_accept=ok");
    expect(docs).toContain("gui_local_dm_start=ok");
    expect(docs).toContain("gui_local_reply=ok");
    expect(docs).toContain("gui_local_media=ok");
    expect(docs).toContain("gui_local_room_tag_set=ok");
    expect(docs).toContain("gui_local_room_tag_removed=ok");
    expect(docs).toContain("gui_local_room_topic=ok");
    expect(docs).toContain("gui_local_room_kick=ok");
    expect(docs).toContain("gui_local_message_source=ok");
    expect(docs).toContain("gui_local_message_forward=ok");
    expect(docs).toContain("gui_local_hide_redacted=ok");
    expect(docs).toContain("gui_local_mention=ok");
    expect(docs).toContain("gui_local_scheduled_create=ok");
    expect(docs).toContain("gui_local_scheduled_reschedule=ok");
    expect(docs).toContain("gui_local_scheduled_cancel=ok");
    expect(docs).toContain("gui_local_markdown=ok");
    expect(docs).toContain("gui_local_slash=ok");
    expect(docs).toContain("gui_local_alias_set=ok");
    expect(docs).toContain("gui_local_alias_clear=ok");
    expect(docs).toContain("gui_local_cjk=ok");
    expect(docs).toContain("gui_local_settings=ok");
    expect(docs).toContain("gui_local_trust_settings=ok");
  });
});
