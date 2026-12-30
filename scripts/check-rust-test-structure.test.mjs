#!/usr/bin/env node

import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import {
  analyzeRustSource,
  checkDesktopTauriCommandRegistrationContract,
  checkDesktopStoreOwnershipContract,
  checkDesktopNativeWindowLifecycleContract,
  checkCoreRuntimePersistenceBlockingPort,
  checkCoreRuntimeExecutorBlockingPort,
  checkCoreRoomActorCommandLoop,
  checkCoreRoomDirectoryJoinOrder,
  checkCoreRoomListKnownBookDelivery,
  checkCoreRoomListNoLegacyProjection,
  checkCoreRoomListRelayOrder,
  checkCoreRoomLiveDirectSubscriptionOrder,
  checkCoreRoomMarkReadOrder,
  checkCoreRoomMentionMembershipRefresh,
  checkCoreRoomMissingSpaceChildRepair,
  checkCoreRoomPinCommandGuard,
  checkCoreRoomPinSettlementOrder,
  checkCoreRoomSpaceInviteCancellationOrder,
  checkCoreRoomSpaceMemberFailureProjection,
  checkCoreRoomSpaceMemberBackgroundFailure,
  checkCoreRoomSyncStartedOwner,
  checkCoreRoomTagNoStaleRefresh,
  checkCoreRoomCreateLinksBeforeCompletion,
  checkCoreStoreFileCredentialCfg,
  checkCoreSearchQueryFailureClassification,
  checkCoreSearchEmptyQueryOwnership,
  checkCoreSearchPageCancellation,
  checkCoreSearchPageWorkKind,
  checkCoreSyncSingleAllRoomsOwner,
  checkCoreThreadsReliableRelays,
  checkCoreTimelineUnsubscribeCleanupOrder,
  checkCoreTimelinePaginationScheduler,
  checkCoreTimelineSendStateDerivation,
  checkCoreTimelineSendSupervision,
  checkCoreQaScrollBackPageEventCount,
  checkCoreTimelineThreadReadReceipts,
  checkSdkLibrarySourceManifest,
  checkSdkPinnedEventMethods,
  findDiscardedSendStateDerivations,
  findForbiddenRowSendStateAssignments,
  findUnprojectedDisplayRowPublishes,
  checkSdkRoomReadMarkerContract,
  checkSdkSessionBackupFence,
  checkStateFocusedContextReducerContract,
  findIncludeStrInvocations,
  findInlineTestModules,
  formatViolation,
  runSourceContractRules,
  scanRepository
} from "./check-rust-test-structure.mjs";

test("core production blocking tasks use the executor port", () => {
  assert.deepEqual(checkCoreRuntimeExecutorBlockingPort(), []);
});

function moduleSource(bodyLines) {
  return `#[cfg(test)]\nmod tests {\n${bodyLines.join("\n")}\n}\n`;
}

test("balances comments, nested braces, strings, byte strings, raw strings, chars, and lifetimes", () => {
  const analysis = analyzeRustSource(
    moduleSource([
      '/* comment with { } */ let _ = "escaped \\\"{\\\"";',
      'let _ = b"}"; let _ = r###"raw { } \"#"###;',
      "let _ = '{'; let _: &'a str = &\"ok\";",
      "fn nested() { if true { let _ = '}'; } }"
    ]),
    { filePath: "fixture.rs" }
  );

  assert.equal(analysis.inlineTestModules.length, 1);
  assert.equal(analysis.inlineTestModules[0].name, "tests");
  assert.equal(analysis.nestedTestModules.length, 0);
});

test("rejects an inline module at the 200 physical-line ceiling", () => {
  const below = findInlineTestModules(moduleSource(Array(196).fill("    const N: usize = 1;")), "fixture.rs");
  const at = findInlineTestModules(moduleSource(Array(197).fill("    const N: usize = 1;")), "fixture.rs");

  assert.equal(below[0].physicalLines, 199);
  assert.equal(at[0].physicalLines, 200);
  assert.equal(below[0].overThreshold, false);
  assert.equal(at[0].overThreshold, true);
});

test("does not confuse a feature named test with cfg(test)", () => {
  const analysis = analyzeRustSource(
    '#[cfg(feature = "test")]\nmod feature_gate { const VALUE: usize = 1; }\n',
    { filePath: "fixture.rs" }
  );

  assert.equal(analysis.inlineTestModules.length, 0);
  assert.equal(analysis.violations.length, 0);
});

test("accepts external and path module declarations", () => {
  const analysis = analyzeRustSource(
    '#[cfg(test)] mod tests;\n#[cfg(test)] #[path = "fixture_tests.rs"] mod path_tests;\n',
    { filePath: "fixture.rs" }
  );

  assert.equal(analysis.inlineTestModules.length, 0);
  assert.equal(analysis.externalTestModules.length, 2);
  assert.equal(analysis.violations.length, 0);
});

test("rejects nested cfg(test) modules from top-level inventory", () => {
  const analysis = analyzeRustSource(
    'fn host() {\n    #[cfg(test)]\n    mod nested { fn check() {} }\n}\n',
    { filePath: "fixture.rs" }
  );

  assert.equal(analysis.inlineTestModules.length, 0);
  assert.deepEqual(analysis.nestedTestModules.map(({ name }) => name), ["nested"]);
  assert.match(formatViolation(analysis.violations[0]), /nested inline cfg\(test\) module/);
});

test("resolves literal and CARGO_MANIFEST_DIR concat include targets", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rust-test-structure-"));
  const crate = path.join(root, "crates", "fixture");
  const sourcePath = path.join(crate, "tests", "contracts.rs");
  fs.mkdirSync(path.dirname(sourcePath), { recursive: true });
  fs.mkdirSync(path.join(crate, "src"), { recursive: true });
  fs.writeFileSync(path.join(crate, "Cargo.toml"), "[package]\nname = \"fixture\"\n");
  fs.writeFileSync(path.join(crate, "src", "lib.rs"), "fn fixture() {}\n");

  const source = `
    const A: &str = include_str!("../src/lib.rs");
    const B: &str = include_str!(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/src/lib.rs"
    ));
  `;
  const includes = findIncludeStrInvocations(source, sourcePath, { repositoryRoot: root });

  assert.deepEqual(includes.map(({ target }) => target), [
    "crates/fixture/src/lib.rs",
    "crates/fixture/src/lib.rs"
  ]);
  assert.equal(includes.every(({ exists }) => exists), true);
});

test("runs representative migrated state, SDK, and src-tauri source-contract rules", () => {
  assert.deepEqual(checkStateFocusedContextReducerContract(), []);
  assert.deepEqual(checkSdkLibrarySourceManifest(), []);
  assert.deepEqual(checkSdkPinnedEventMethods(), []);
  assert.deepEqual(checkSdkRoomReadMarkerContract(), []);
  assert.deepEqual(checkSdkSessionBackupFence(), []);
  assert.deepEqual(checkDesktopTauriCommandRegistrationContract(), []);
  assert.deepEqual(checkDesktopNativeWindowLifecycleContract(), []);
});

test("core blocking tasks use the executor port, excluding test modules", () => {
  assert.deepEqual(checkCoreRuntimeExecutorBlockingPort(), []);
  const srcRoot = fs.mkdtempSync(path.join(os.tmpdir(), "core-blocking-port-"));
  try {
    const blocking = "fn work() { tokio::task::spawn_blocking(|| ()); }";
    for (const [file, source] of Object.entries({
      "executor.rs": "pub fn spawn_blocking() { tokio::task::spawn_blocking(|| ()); }",
      "actor.rs": `#[cfg(test)] mod tests { ${blocking} }`,
      "tests.rs": blocking,
      "actor/fixture_tests.rs": blocking,
      "actor/tests/nested.rs": blocking,
      "actor/nested.rs": blocking,
    })) {
      fs.mkdirSync(path.dirname(path.join(srcRoot, file)), { recursive: true });
      fs.writeFileSync(path.join(srcRoot, file), source);
    }
    const failures = checkCoreRuntimeExecutorBlockingPort({ srcRoot });
    assert.equal(failures.length, 1);
    assert.match(JSON.stringify(failures), /actor\/nested.rs bypasses executor::spawn_blocking/u);
  } finally {
    fs.rmSync(srcRoot, { recursive: true, force: true });
  }
});

function tauriFixture(files) {
  const srcRoot = fs.mkdtempSync(path.join(os.tmpdir(), "tauri-commands-"));
  const write = (relativePath, text) => {
    fs.mkdirSync(path.dirname(path.join(srcRoot, relativePath)), { recursive: true });
    fs.writeFileSync(path.join(srcRoot, relativePath), text);
  };
  write("lib.rs", "fn run() { tauri::generate_handler![commands::account::registered]; }\n");
  write("commands/account.rs", "#[tauri::command]\npub async fn registered() {}\n");
  for (const [relativePath, text] of Object.entries(files)) write(relativePath, text);
  return srcRoot;
}

test("command registration guard passes on a registered fixture", () => {
  assert.deepEqual(checkDesktopTauriCommandRegistrationContract({ srcRoot: tauriFixture({}) }), []);
});

test("command registration guard reads command files outside the old hard-coded list", () => {
  const srcRoot = tauriFixture({
    "commands/native_attention/notification.rs": "#[tauri::command]\npub(crate) async fn unregistered_nested() {}\n"
  });
  const failures = checkDesktopTauriCommandRegistrationContract({ srcRoot });
  assert.equal(failures.length, 1);
  assert.match(failures[0].message ?? JSON.stringify(failures[0]), /unregistered_nested/);
});

test("command registration guard collects synchronous and stacked-attribute commands", () => {
  const srcRoot = tauriFixture({
    "commands/account.rs": "#[tauri::command]\npub async fn registered() {}\n#[tauri::command]\npub fn unregistered_sync() {}\n#[tauri::command]\n#[allow(dead_code)]\npub(crate) fn unregistered_stacked() {}\n"
  });
  const text = JSON.stringify(checkDesktopTauriCommandRegistrationContract({ srcRoot }));
  assert.match(text, /unregistered_sync/);
  assert.match(text, /unregistered_stacked/);
});

test("pins the scroll-back scenario's page size to the renderer's", () => {
  assert.deepEqual(checkCoreQaScrollBackPageEventCount(), []);
});

test("rejects a scroll-back page size the renderer never requests", () => {
  const failures = checkCoreQaScrollBackPageEventCount({
    productSource: "const TIMELINE_PAGE_EVENT_COUNT: u16 = 100;",
    copySource: "const RENDERER_PAGE_EVENT_COUNT: u16 = 50;"
  });
  assert.equal(failures.length, 1);
  assert.match(formatViolation(failures[0]), /scroll-back page size 50 does not match the renderer's 100/);
});

test("reports a page size missing from either side", () => {
  const missingCopy = checkCoreQaScrollBackPageEventCount({
    productSource: "const TIMELINE_PAGE_EVENT_COUNT: u16 = 100;",
    copySource: "const RENDERER_PAGE_EVENT_COUNT_HINT: &str = \"100\";"
  });
  assert.equal(missingCopy.length, 1);
  assert.match(formatViolation(missingCopy[0]), /RENDERER_PAGE_EVENT_COUNT is missing/);
  const missingProduct = checkCoreQaScrollBackPageEventCount({
    productSource: "// page size moved next door",
    copySource: "const RENDERER_PAGE_EVENT_COUNT: u16 = 100;"
  });
  assert.equal(missingProduct.length, 1);
  assert.match(formatViolation(missingProduct[0]), /TIMELINE_PAGE_EVENT_COUNT is missing/);
});

test("runs representative migrated core source-contract rules", () => {
  for (const check of [
    checkCoreRuntimePersistenceBlockingPort,
    checkCoreSearchQueryFailureClassification,
    checkCoreSearchEmptyQueryOwnership,
    checkCoreSearchPageCancellation,
    checkCoreSearchPageWorkKind,
    checkCoreSyncSingleAllRoomsOwner,
    checkCoreThreadsReliableRelays
  ]) assert.deepEqual(check(), []);
});

test("runs representative migrated timeline source-contract rules", () => {
  for (const check of [
    checkCoreTimelineUnsubscribeCleanupOrder,
    checkCoreTimelinePaginationScheduler,
    checkCoreTimelineSendStateDerivation,
    checkCoreTimelineSendSupervision,
    checkCoreTimelineThreadReadReceipts
  ]) assert.deepEqual(check(), []);
});

test("the startup projection is pinned after the send queue replay", () => {
  // #1851: rule 1 only requires the projection's call chain, so moving the
  // subscribe back below `initial_display_context` would keep every rule and
  // test green while the canon claim ("the startup projection is built after
  // `subscribe()` replayed the echoes") became false. This fixture inverts the
  // real spawn path, leaving the send-status tables declared above the
  // projection, and requires the ordering failure.
  const actor = fs.readFileSync(
    new URL("../crates/koushi-core/src/timeline/actor.rs", import.meta.url),
    "utf8"
  );
  assert.deepEqual(checkCoreTimelineSendStateDerivation({ actorSource: actor }), []);

  const subscribeStart = actor.indexOf(
    "        if let Ok(room_id) = matrix_sdk::ruma::RoomId::parse(&room_id)\n"
  );
  const subscribeEndMarker = "            send_queue_updates = Some(update_rx);\n        }\n";
  const subscribeEnd = actor.indexOf(subscribeEndMarker, subscribeStart) + subscribeEndMarker.length;
  const projectionStart = actor.indexOf(
    "        let initial_display_context = DisplayProjectionContext::for_timeline("
  );
  const projectionEndMarker = "\n        );\n";
  const projectionEnd = actor.indexOf(projectionEndMarker, projectionStart) + projectionEndMarker.length;
  assert.ok(
    subscribeStart >= 0
      && subscribeEnd > subscribeStart
      && projectionEnd > projectionStart
      && subscribeStart < projectionStart,
    "the fixture anchors must still match the spawn path"
  );

  const reordered =
    actor.slice(0, subscribeStart)
    + actor.slice(subscribeEnd, projectionEnd)
    + actor.slice(subscribeStart, subscribeEnd)
    + actor.slice(projectionEnd);
  const failures = checkCoreTimelineSendStateDerivation({ actorSource: reordered });
  assert.ok(
    failures.some(({ message }) =>
      message === "the startup projection is built before the send queue replayed its local echoes"),
    `the inverted order must be refused, got ${JSON.stringify(failures)}`
  );
});

test("the two echo-only send-table seeds must carry a resolved recoverable failure", () => {
  // #1851: the echo rebuild and the actor's startup seed both record `Sending`
  // for anything a recoverable failure stopped, so either one, left alone,
  // republishes a stopped room as sending. These fixtures cut the carry out of
  // the real functions by locating the statement, not by matching its formatting.
  const carrierSource = (path) => fs.readFileSync(new URL(path, import.meta.url), "utf8");
  const outbound = carrierSource("../crates/koushi-core/src/timeline/outbound_send.rs");
  const actor = carrierSource("../crates/koushi-core/src/timeline/actor.rs");
  const clean = (sources) =>
    checkCoreTimelineSendStateDerivation(sources).filter(({ message }) =>
      message.includes("local echoes")
    );
  assert.deepEqual(clean({ outboundSource: outbound, actorSource: actor }), []);

  const dropStatement = (source, fromMarker, statement) => {
    const from = source.indexOf(fromMarker);
    assert.ok(from >= 0, `the fixture anchors must still match: ${fromMarker}`);
    const call = source.indexOf(statement, from);
    assert.ok(call >= 0, `the fixture must still find ${statement.trim()}`);
    const end = source.indexOf(";", call) + 1;
    const lineStart = source.lastIndexOf("\n", call) + 1;
    return source.slice(0, lineStart) + source.slice(end);
  };

  assert.ok(
    checkCoreTimelineSendStateDerivation({
      outboundSource: dropStatement(
        outbound,
        "async fn resync_send_queue_statuses(",
        "carry_resolved_send_failures("
      ),
      actorSource: actor,
    }).some(({ message }) => message === "the send table is rebuilt from local echoes without carrying the resolved failure"),
    "a lag rebuild without the carry must be refused"
  );
  assert.ok(
    checkCoreTimelineSendStateDerivation({
      outboundSource: outbound,
      actorSource: dropStatement(actor, "pub(super) async fn spawn(", "carry_resolved_send_failures("),
    }).some(({ message }) => message === "a replacement actor seeds its send table from local echoes alone"),
    "a startup seed without the carry must be refused"
  );
});

test("the send-state tripwire rejects a row write outside the derivation", () => {
  // #1846: a rendered send state is derived at projection time. The scan is token
  // based, so a multi-line write, a write buried in a long function, a copied
  // struct field and the `..rest` shorthand are all writes; a comment, a
  // parameter and an explicit `None` are not.
  const longFunction = [
    "fn a_long_publisher(item: &mut TimelineItem, slot: &mut Slot) {",
    ...Array.from({ length: 30 }, (_, index) => `    let step_${index} = ${index};`),
    "    slot.item",
    "        .send_state =",
    "        Some(TimelineSendState::NotSent { reason: Recoverable });",
    "}",
    "// item.send_state = Some(TimelineSendState::Sending); is not a write",
    "fn pending_base(projection: &mut Projection) {",
    "    projection.item.send_state = Some(TimelineSendState::Sending);",
    "}"
  ].join("\n");
  const offenders = findForbiddenRowSendStateAssignments({
    "crates/koushi-core/src/timeline/relay.rs": [
      "fn publish(item: &mut TimelineItem) {",
      "    item",
      "        .send_state =",
      "        Some(TimelineSendState::Sending);",
      "}",
      "fn copy(previous: &TimelineItem) -> TimelineItem {",
      "    TimelineItem { send_state: previous.send_state.clone(), ..previous.clone() }",
      "}",
      "fn shorthand(previous: TimelineItem) -> TimelineItem {",
      "    TimelineItem { send_state, ..previous }",
      "}"
    ].join("\n"),
    "crates/koushi-core/src/timeline/actor.rs": longFunction,
    "crates/koushi-core/src/timeline/display_projection.rs": [
      "fn template(existing: &TimelineItem) -> TimelineItem {",
      "    TimelineItem {",
      "        send_state: None,",
      "        ..existing.clone()",
      "    }",
      "}",
      "fn declare(send_state: TimelineSendState) {}"
    ].join("\n"),
    // The boundary files are exempt only inside the functions that own the write.
    "crates/koushi-core/src/timeline/item_projection.rs": [
      "impl SendStateAuthority {",
      "    fn sdk_item_to_timeline_item_with_send_states() {",
      "        item.send_state = timeline_send_state_from_sdk(event_item.send_state());",
      "    }",
      "}",
      "fn somewhere_else(item: &mut TimelineItem) {",
      "    item.send_state = Some(TimelineSendState::Sending);",
      "}"
    ].join("\n"),
    "crates/koushi-core/src/timeline/outbound_send.rs": [
      "fn pending_send_item() {",
      "    TimelineItem { send_state: Some(TimelineSendState::Sending), ..Default::default() }",
      "}",
      "fn not_a_base_writer(item: &mut TimelineItem) {",
      "    item.send_state = Some(TimelineSendState::Sent);",
      "}"
    ].join("\n")
  });

  // Each entry names the line that writes, not the line the statement started on
  // and not the function the whole file is named after.
  assert.deepEqual(offenders, [
    "relay.rs:3 (publish)",
    "relay.rs:7 (copy)",
    "relay.rs:10 (shorthand)",
    "actor.rs:33 (a_long_publisher)",
    "actor.rs:38 (pending_base)",
    "item_projection.rs:7 (somewhere_else)",
    "outbound_send.rs:5 (not_a_base_writer)"
  ]);
});

test("the send-state tripwire rejects a discarded derivation", () => {
  // #1846: `let _ =`, a bare and multiline call statement, `discard!(..)`,
  // `discard!{ .. }`, `black_box(..)` and `drop(..)` throw the derivation away,
  // which is how a dead boundary used to survive the scan.
  const offenders = findDiscardedSendStateDerivations({
    "crates/koushi-core/src/timeline/relay.rs": [
      "fn publish(authority: &SendStateAuthority) {",
      "    let _ = authority.derive(None, Some(\"txn\"), true);",
      "    discard!(authority.derive(None, Some(\"txn\"), true));",
      "    discard! { authority.derive(None, Some(\"txn\"), true) }",
      "    core::hint::black_box(authority.derive(None, Some(\"txn\"), true));",
      "    drop(retry_admission(&authority, \"txn\", None, true));",
      "    authority",
      "        .derive(None, Some(\"txn\"), true);",
      "    SendStateAuthority::new(&statuses).derive(None, Some(\"txn\"), true);",
      "    let admitted = retry_admission(&authority, \"txn\", None, true);",
      "    if retry_admission(&authority, \"txn\", None, true).is_err() { return; }",
      "}"
    ].join("\n")
  });

  assert.deepEqual(offenders, [
    "relay.rs:2",
    "relay.rs:3",
    "relay.rs:4",
    "relay.rs:5",
    "relay.rs:6",
    "relay.rs:8",
    "relay.rs:9"
  ]);
});

test("the display-row gate rejects a publish that skips the projection", () => {
  // #1851: the public row list comes from one boundary. Every offender below is
  // the same token sequence as its one-line spelling, including the bare
  // multi-line call a text scan misses (`install_row(` was that blind spot).
  const offenders = findUnprojectedDisplayRowPublishes({
    "crates/koushi-core/src/timeline/display_projection.rs": [
      "pub(super) struct DisplayProjectionState {",
      "    display_items: Vec<TimelineItem>,",
      "}",
      "pub(super) struct Rows<T> {",
      "    display_items: Vec<T>,",
      "}",
      "impl DisplayProjectionState {",
      "    pub(super) fn from_canonical_window(items: &[TimelineItem]) -> Self {",
      "        let display_items = items.to_vec();",
      "        let mut state = Self { display_items, ..Default::default() };",
      "        state",
      "    }",
      "    pub(super) fn same_rows(&self, other: &Self) -> bool {",
      "        self.display_items == other.display_items",
      "    }",
      "    pub(super) fn reproject(&mut self, context: &DisplayProjectionContext) -> Vec<TimelineDiff> {",
      "        self",
      "            .render_display_items",
      "            (context, false);",
      "        Vec::new()",
      "    }",
      "}",
      "fn projected_elsewhere(&mut self, context: &DisplayProjectionContext) {",
      "    self.display_items = project_display_rows(self, context);",
      "}",
      "fn context(kind: &TimelineKind, observation: &TimelineViewportObservation) -> DisplayProjectionContext {",
      "    DisplayProjectionContext::for_timeline(kind, observation)",
      "        .with_send_states(&HashMap::new())",
      "        .with_own_avatar(None, None)",
      "}",
      "fn context_without_avatar(kind: &TimelineKind, observation: &TimelineViewportObservation) -> DisplayProjectionContext {",
      "    DisplayProjectionContext::for_timeline(kind, observation)",
      "        .with_send_states(&HashMap::new())",
      "}",
      "fn rematerialized(items: &[TimelineItem], context: &DisplayProjectionContext) -> Self {",
      "    let rebuilt = Self::from_canonical_window(items, 0..items.len());",
      "    rebuilt.reproject(context)",
      "}"
    ].join("\n"),
    "crates/koushi-core/src/timeline/display_projection/rows.rs": [
      "fn render_display_items(&mut self, context: &DisplayProjectionContext) {",
      "    let rows = project_display_rows(self, context);",
      "    self.display_items = rows;",
      "}",
      "fn project_display_rows(state: &DisplayProjectionState, context: &DisplayProjectionContext) {",
      "    assemble_display_rows(state, context)",
      "}",
      "fn assemble_display_rows(state: &DisplayProjectionState) {}",
      "fn another_writer(&mut self, context: &DisplayProjectionContext) {",
      "    let rows = project_display_rows(self, context);",
      "    self.display_items = rows;",
      "}",
      // The renderer itself may not write rows it has not projected yet.
      "fn render_display_items(&mut self, context: &DisplayProjectionContext) {",
      "    self.display_items = Vec::new();",
      "    let rows = project_display_rows(self, context);",
      "}"
    ].join("\n"),
    "crates/koushi-core/src/timeline/relay.rs": [
      "fn publish(state: &DisplayProjectionState, context: &DisplayProjectionContext) {",
      "    assemble_display_rows",
      "        (state, context);",
      "}",
      "fn copy(state: &DisplayProjectionState, context: &DisplayProjectionContext) {",
      "    self.display_items = assemble_display_rows(state, context);",
      "}",
      "fn rebuild(items: &[TimelineItem]) -> DisplayProjectionState {",
      "    DisplayProjectionState { display_items: items.to_vec(), ..Default::default() }",
      "}",
      "fn context_for(kind: &TimelineKind, observation: &TimelineViewportObservation) -> DisplayProjectionContext {",
      "    DisplayProjectionContext::for_timeline(kind, observation)",
      "        .with_thread_roots(order, roots)",
      "}",
      "fn commit_without_projection(items: &[TimelineItem]) -> DisplayProjectionState {",
      "    let candidate = DisplayProjectionState::from_canonical_window(items, 0..items.len());",
      "    candidate",
      "}",
      // A function *named* after an entry point is not a call to one.
      "fn reset_bounded(items: &[TimelineItem]) -> DisplayProjectionState {",
      "    DisplayProjectionState::from_canonical_window(items, 0..items.len())",
      "}"
    ].join("\n")
  });

  // Each entry names the line that publishes, and the function that owns it. A
  // copy that also assembles rows is refused by both rules, on the same line.
  assert.deepEqual(offenders, [
    "display_projection.rs:24 (projected_elsewhere) writes the public row list without the projection",
    "display_projection.rs:32 (context_without_avatar) builds a projection context without the account avatar",
    "display_projection/rows.rs:11 (another_writer) writes the public row list without the projection",
    "display_projection/rows.rs:14 (render_display_items) writes the public row list without the projection",
    "relay.rs:2 (publish) assembles public rows outside the projection",
    "relay.rs:6 (copy) writes the public row list without the projection",
    "relay.rs:6 (copy) assembles public rows outside the projection",
    "relay.rs:9 (rebuild) seeds the public row list outside the window constructors",
    "relay.rs:12 (context_for) builds a projection context without the send authority",
    "relay.rs:12 (context_for) builds a projection context without the account avatar",
    "relay.rs:16 (commit_without_projection) builds a window and never projects it",
    "relay.rs:20 (reset_bounded) builds a window and never projects it"
  ]);
});

test("the public row list is not mutated in place before the renderer projected (#2701)", () => {
  const file = "crates/koushi-core/src/timeline/display_projection/rows.rs";
  const renderer = (...body) => ({
    [file]: ["fn render_display_items(&mut self, context: &DisplayProjectionContext) {", ...body, "}"].join("\n")
  });
  const project = "    let placed = project_display_rows(self, context);";
  const refused = (line) => [
    `display_projection/rows.rs:${line} (render_display_items) writes the public row list without the projection`
  ];

  // Every form that can change the list, not only a direct assignment.
  for (const write of [
    "    let displayed = std::mem::take(&mut self.display_items);",
    "    let displayed = std::mem::replace(&mut self.display_items, Vec::new());",
    "    place_rows(&mut self.display_items, placed);",
    "    let rows = &mut state.rows.display_items[1..];",
    "    let rows = &mut (self.display_items);",
    "    let rows = &mut ((self.display_items[0]));",
    "    let rows = &mut (*self).display_items;",
    "    let rows = &raw mut (self.display_items);",
    "    let ref mut rows = self.display_items;",
    "    let ref mut row = self.display_items[0];",
    "    self.display_items = Vec::new();",
    "    self.display_items[0] = row;",
    "    self.display_items[0].send_state = None;",
    "    self.display_items[0].is_hidden ^= true;",
    "    self.display_items[0].timestamp_ms += 1;",
    "    (self.display_items[0].is_hidden) |= true;",
    "    (self.display_items).clear();",
    "    self.display_items.clear();",
    "    let rows = self.display_items.drain(..);",
    "    for row in self.display_items[1..].iter_mut() {}"
  ]) {
    assert.deepEqual(findUnprojectedDisplayRowPublishes(renderer(write, project)), refused(2), write);
    assert.deepEqual(findUnprojectedDisplayRowPublishes(renderer(project, write)), [], write);
    // Projecting first does not make another function a writer.
    assert.deepEqual(
      findUnprojectedDisplayRowPublishes({
        "crates/koushi-core/src/timeline/relay.rs": ["fn publish(&mut self) {", project, write, "}"].join("\n")
      }),
      ["relay.rs:3 (publish) writes the public row list without the projection"],
      write
    );
  }

  // Reading the list is not a write, wherever it happens.
  for (const read of [
    "    let rows = &self.display_items;",
    "    let rows = &(self.display_items);",
    "    let mut hidden = self.display_items[0].is_hidden;",
    "    let ref mut count = self.display_items.len();",
    "    let hidden = self.display_items[0].is_hidden;",
    "    let flipped = self.display_items[0].is_hidden ^ true;",
    "    let same = self.display_items[0].body == other.body;",
    "    let matched = match true { x if x == self.display_items[0].is_hidden => true, _ => false };",
    "    let count = (self.display_items).len();",
    "    let count = self.display_items[..index].iter().rev().count();",
    "    let found = self.display_items.iter().position(|item| shows(item));"
  ]) {
    assert.deepEqual(findUnprojectedDisplayRowPublishes(renderer(read, project)), [], read);
  }
});

test("timeline source-contract failures stay closed-token and private-data-free", () => {
  const message = formatViolation({
    kind: "source-contract",
    rule: "core.timeline.send_queue_supervision",
    message: "missing manager terminal marker"
  });

  assert.equal(
    message,
    "core.timeline.send_queue_supervision: missing manager terminal marker"
  );
  assert.doesNotMatch(message, /SECRET|@|!|synthetic-room|private-path/);
});

test("scoped core sources contain no Rust-source include embeddings", () => {
  const scoped = scanRepository().rustSourceIncludes.filter(({ file }) =>
    file === "crates/koushi-core/src/runtime.rs" ||
    file.startsWith("crates/koushi-core/src/runtime/") ||
    [
      "crates/koushi-core/src/search.rs",
      "crates/koushi-core/src/search_crawler.rs",
      "crates/koushi-core/src/sync.rs",
      "crates/koushi-core/src/threads_list.rs",
      "crates/koushi-core/src/executor.rs",
      "crates/koushi-core/src/send_diagnostics.rs",
      "crates/koushi-core/src/renderable_thumbnail.rs"
    ].includes(file)
  );
  assert.deepEqual(scoped, []);
});

test("timeline sources contain no Rust-source include embeddings", () => {
  const includes = scanRepository().rustSourceIncludes.filter(({ file }) =>
    file.startsWith("crates/koushi-core/src/timeline/")
  );
  assert.deepEqual(includes, []);
});

test("room and credential source contracts have direct checker rules and no embeddings", () => {
  const scopedFiles = [
    "crates/koushi-store/src/credential_backend.rs",
    ...scanRepository().files
      .filter((file) => file.startsWith("crates/koushi-core/src/room/"))
  ];
  const includes = scanRepository().rustSourceIncludes.filter(({ file }) =>
    scopedFiles.includes(file)
  );
  assert.deepEqual(includes, []);

  const checks = [
    checkCoreRoomActorCommandLoop,
    checkCoreRoomSyncStartedOwner,
    checkCoreRoomDirectoryJoinOrder,
    checkCoreRoomLiveDirectSubscriptionOrder,
    checkCoreRoomListNoLegacyProjection,
    checkCoreRoomListRelayOrder,
    checkCoreRoomListKnownBookDelivery,
    checkCoreRoomMentionMembershipRefresh,
    checkCoreRoomMarkReadOrder,
    checkCoreRoomTagNoStaleRefresh,
    checkCoreRoomCreateLinksBeforeCompletion,
    checkCoreRoomMissingSpaceChildRepair,
    checkCoreRoomPinSettlementOrder,
    checkCoreRoomPinCommandGuard,
    checkCoreRoomSpaceMemberFailureProjection,
    checkCoreRoomSpaceMemberBackgroundFailure,
    checkCoreRoomSpaceInviteCancellationOrder,
    checkCoreStoreFileCredentialCfg
  ];
  assert.deepEqual(checks.flatMap((check) => check()), []);
});

test("all desktop source-contract rules pass", () => {
  assert.deepEqual(
    runSourceContractRules().filter(({ rule }) => rule?.startsWith("desktop.")),
    []
  );
});

test("desktop account manager must receive the scoped exclusive store", () => {
  const source = fs.readFileSync(new URL("../apps/desktop/src-tauri/src/lib.rs", import.meta.url), "utf8");
  assert.deepEqual(checkDesktopStoreOwnershipContract(source), []);
  for (const removed of ["store.with_exclusive_store_root()", "if root.exclusive", "start_account_runtime_manager_for_tauri(root)"]) {
    assert.ok(checkDesktopStoreOwnershipContract(source.replace(removed, "")).length > 0);
  }
});

test("desktop shutdown guard rejects skipped acknowledgement and premature restart", () => {
  const source = fs.readFileSync(new URL("../apps/desktop/src-tauri/src/lib.rs", import.meta.url), "utf8");
  assert.deepEqual(checkDesktopNativeWindowLifecycleContract(source), []);
  for (const [before, after] of [
    ["state.wait_for_startup_restore().await", "Ok(())"],
    ["state.close_reader_subscriptions().await;", "state.runtime.shutdown_all_checked().await;"],
    ["await_core_exit(CORE_EXIT_TIMEOUT,", "state.runtime.shutdown_all_checked().await;"],
    ["restore_result.is_err() || shutdown_result.is_err()", "false"],
    ["updater.await;", "/* updater join removed */"],
    ["restart_after_shutdown.swap(true", "restart_after_shutdown.load(/* no intent */"],
    ["quit_stage.store(QuitStage::ForcedExit.repr()", "quit_stage.store(QuitStage::ShutdownComplete.repr()"],
  ]) {
    assert.ok(source.includes(before), `mutation target missing: ${before}`);
    assert.ok(checkDesktopNativeWindowLifecycleContract(source.replace(before, after)).length > 0);
  }
  const start = source.indexOf("fn request_application_restart_with");
  const end = source.indexOf("pub(crate) fn request_application_restart", start);
  assert.ok(start >= 0 && end > start);
  const premature = source.slice(0, start)
    + source.slice(start, end).replace("exit.ordinary_exit()", "exit.final_restart()")
    + source.slice(end);
  assert.ok(checkDesktopNativeWindowLifecycleContract(premature).some(({ message }) =>
    message === "restart bypasses ordinary shutdown admission"));
});

test("registers the complete account source-contract rule set", () => {
  assert.deepEqual(
    runSourceContractRules().filter(({ rule }) => rule?.startsWith("core.account.")),
    []
  );
});

test("account source-contract failures stay closed-token and private-data-free", () => {
  const message = formatViolation({
    kind: "source-contract",
    rule: "core.account.restore_trace",
    message: "missing required restore marker"
  });

  assert.equal(
    message,
    "core.account.restore_trace: missing required restore marker"
  );
  assert.doesNotMatch(message, /SECRET|@|!|synthetic-room|private-path/);
});

test("src-tauri source-contract failures stay closed-token and private-data-free", () => {
  const message = formatViolation({
    kind: "source-contract",
    rule: "desktop.native.window_lifecycle_contract",
    message: "missing required lifecycle marker"
  });

  assert.equal(
    message,
    "desktop.native.window_lifecycle_contract: missing required lifecycle marker"
  );
  assert.doesNotMatch(message, /SECRET|@|!|synthetic-room|private-path/);
});

test("formats source-contract failures without source contents", () => {
  const message = formatViolation({
    kind: "source-contract",
    rule: "sdk.room_read_marker_contract",
    message: "mark_room_as_read is missing private_read_receipt"
  });

  assert.equal(
    message,
    "sdk.room_read_marker_contract: mark_room_as_read is missing private_read_receipt"
  );
  assert.doesNotMatch(message, /SECRET|@|!/);
});

test("allows exactly the four current non-Rust artifacts and keeps source diagnostics private", () => {
  const repositoryRoot = "/workspace";
  const sources = [
    ["crates/koushi-state/tests/state/focused_context_state.rs", 'include_str!("../../../../docs/architecture/state-machine.md");'],
    ["apps/desktop/src-tauri/src/lib.rs", 'include_str!("../capabilities/windows-overlay.json");'],
    ["apps/desktop/src-tauri/src/core_event_forwarder.rs", 'include_str!("../../src/domain/coreEvents.generated.json");\ninclude_str!("../../src/domain/coreEvents.generated.json");'],
    ["apps/desktop/src-tauri/src/lib.rs", 'include_str!("lib.rs");']
  ];
  const analyses = sources.map(([filePath, source]) => analyzeRustSource(source, { filePath, repositoryRoot }));
  const includes = analyses.flatMap(({ includes }) => includes);

  assert.equal(includes.length, 5);
  assert.equal(includes.filter(({ allowedNonRust }) => allowedNonRust).length, 4);
  assert.equal(includes.filter(({ rustSource }) => rustSource).length, 1);
  const violation = analyses.at(-1).violations[0];
  assert.match(formatViolation(violation), /lib\.rs/);
  assert.doesNotMatch(formatViolation(violation), /SECRET/);
});
