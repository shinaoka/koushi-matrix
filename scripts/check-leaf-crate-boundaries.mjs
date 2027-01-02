#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDirectory = path.dirname(fileURLToPath(import.meta.url));
const repositoryRoot = path.resolve(scriptDirectory, "..");

export const testkitTargets = [
  "account_notification_ownership.rs",
  "command_redaction.rs",
  "composer_draft_lifecycle.rs",
  "composer_draft_wire.rs",
  "device_display_name.rs",
  "dm_space_ids.rs",
  "event_cache_lifecycle.rs",
  "event_cache_read_error.rs",
  "event_redaction.rs",
  "issue_1105_authentication_audit.rs",
  "issue_1105_lifecycle_audit.rs",
  "local_store_migration.rs",
  "login_store_lifecycle.rs",
  "media_staging.rs",
  "media_staging_b2.rs",
  "oauth_authorization_code.rs",
  "pending_login_journal.rs",
  "request_outcome.rs",
  "request_outcome_a2a.rs",
  "request_outcome_a2b.rs",
  "request_outcome_a2c.rs",
  "room_address.rs",
  "room_subscription_residency.rs",
  "runtime_account_management.rs",
  "runtime_activity.rs",
  "runtime_command_admission.rs",
  "runtime_event_navigation_context.rs",
  "runtime_core.rs",
  "runtime_e2ee.rs",
  "runtime_intent_lifecycle.rs",
  "runtime_navigation.rs",
  "runtime_navigation_network.rs",
  "runtime_notification_settings.rs",
  "runtime_room_list_sync.rs",
  "runtime_room_preferences.rs",
  "runtime_room_selection_scale.rs",
  "runtime_scheduled_send.rs",
  "runtime_search.rs",
  "runtime_session.rs",
  "runtime_settings.rs",
  "runtime_timeline.rs",
  "send_queue_fast.rs",
  "stack_budget.rs",
  "state_poll_watchdog.rs",
  "state_wait_watchdog.rs",
  "thread_bundled_reply_timestamp.rs"
].map((file) => {
  if (file === "runtime_navigation.rs" || file === "stack_budget.rs") return file;
  return `${file.startsWith("runtime_") ? "runtime" : "contracts"}/${file}`;
}).concat(["contracts/main.rs", "runtime/main.rs"]);

export const coreLocalIntegrationTargets = [
  "display_demand.rs",
  "emoji_picker_size.rs",
  "gif_picker.rs",
  "link_preview.rs",
  "local_upload.rs",
  "media_ownership_2605.rs",
  "media_save.rs",
  "native_artifact_boundary.rs",
  "quick_reactions.rs",
  // Exercise the production runtime without the testkit's test-hooks feature.
  "runtime_stack.rs",
  "sliding_sync_diagnostics.rs",
  "staged_reclamation.rs",
  "webview_memory_cache.rs"
].map((file) => `core/${file}`).concat(["core/main.rs"]);

function read(root, relativePath) {
  const absolutePath = path.join(root, relativePath);
  return fs.existsSync(absolutePath) ? fs.readFileSync(absolutePath, "utf8") : null;
}

function rustSources(root, relativeDirectory) {
  const absoluteDirectory = path.join(root, relativeDirectory);
  if (!fs.existsSync(absoluteDirectory)) return [];
  return fs.readdirSync(absoluteDirectory, { withFileTypes: true }).flatMap((entry) => {
    const relativePath = path.join(relativeDirectory, entry.name);
    if (entry.isDirectory()) return rustSources(root, relativePath);
    return entry.isFile() && entry.name.endsWith(".rs")
      ? [[relativePath, fs.readFileSync(path.join(root, relativePath), "utf8")]]
      : [];
  });
}

function manifestHasDependency(manifest, dependency) {
  return new RegExp(`^${dependency}\\s*=`, "mu").test(manifest);
}

function directRustFiles(root, relativeDirectory) {
  const directory = path.join(root, relativeDirectory);
  if (!fs.existsSync(directory)) return [];
  return fs
    .readdirSync(directory, { withFileTypes: true })
    .flatMap((entry) => {
      if (entry.isFile() && entry.name.endsWith(".rs")) return [entry.name];
      const suite = path.join(directory, entry.name);
      if (!entry.isDirectory() || !fs.existsSync(path.join(suite, "main.rs"))) return [];
      return fs.readdirSync(suite, { withFileTypes: true })
        .filter((file) => file.isFile() && file.name.endsWith(".rs"))
        .map((file) => `${entry.name}/${file.name}`);
    })
    .sort();
}

// The testkit is a non-default member, so CI must select it either by name or
// through a `--workspace` test invocation that does not exclude it.
function ciRunsCoreTestkit(ci) {
  if (ci.includes("cargo test -p koushi-core-testkit")) return true;
  return ci
    .split("\n")
    .some(
      (line) =>
        /\bcargo test\b[^\n]*--workspace\b/u.test(line) &&
        !/--exclude[ =]koushi-core-testkit\b/u.test(line)
    );
}

export function findLeafCrateBoundaryViolations(root) {
  const violations = [];
  const workspace = read(root, "Cargo.toml") ?? "";
  const storeManifest = read(root, "crates/koushi-store/Cargo.toml");
  const coreManifest = read(root, "crates/koushi-core/Cargo.toml") ?? "";
  const qaManifest = read(root, "crates/koushi-qa/Cargo.toml") ?? "";
  const testkitManifest = read(root, "crates/koushi-core-testkit/Cargo.toml");
  const searchManifest = read(root, "crates/koushi-search/Cargo.toml");
  const mediaManifest = read(root, "crates/koushi-media/Cargo.toml");
  const projectionManifest = read(root, "crates/koushi-core-projection/Cargo.toml");
  const nativeWorkspace = read(root, "spikes/gpui-client/Cargo.toml") ?? "";
  const nativeTimelineManifest = read(root, "spikes/gpui-client/timeline/Cargo.toml");
  const ci = read(root, ".github/workflows/ci.yml") ?? "";
  const storeSources = rustSources(root, "crates/koushi-store/src");
  const searchSources = rustSources(root, "crates/koushi-search/src");
  const mediaSources = rustSources(root, "crates/koushi-media/src");
  const projectionSources = rustSources(root, "crates/koushi-core-projection/src");
  const nativeTimelineSources = rustSources(root, "spikes/gpui-client/timeline/src");
  const nativeConsumerSources = ["bridge", "app"].flatMap((member) =>
    rustSources(root, `spikes/gpui-client/${member}/src`)
  );
  const coreSources = rustSources(root, "crates/koushi-core/src");
  const qaSources = rustSources(root, "crates/koushi-qa/src");
  const coreActorSources = coreSources.filter(([relativePath]) =>
    /crates\/koushi-core\/src\/(?:account|room|timeline)\//u.test(relativePath)
      && !relativePath.endsWith("/tests.rs")
      && !relativePath.endsWith("/test_support.rs")
      && !relativePath.endsWith("/test_source.rs")
  );

  if (!workspace.includes('"crates/koushi-store"')) {
    violations.push("workspace member missing: crates/koushi-store");
  }
  const defaultMembers = workspace.match(/default-members\s*=\s*\[([\s\S]*?)\]/mu)?.[1] ?? "";
  if (!defaultMembers.includes('"crates/koushi-store"')) {
    violations.push("default workspace member missing: crates/koushi-store");
  }
  if (!workspace.includes('"crates/koushi-core-testkit"')) {
    violations.push("workspace member missing: crates/koushi-core-testkit");
  }
  if (defaultMembers.includes('"crates/koushi-core-testkit"')) {
    violations.push("koushi-core-testkit must not be a default workspace member");
  }
  for (const member of ["crates/koushi-search", "crates/koushi-media", "crates/koushi-core-projection"]) {
    if (!workspace.includes(`"${member}"`)) {
      violations.push(`workspace member missing: ${member}`);
    }
  }

  if (!/^members\s*=\s*\[[^\]]*"timeline"/mu.test(nativeWorkspace)) {
    violations.push("native workspace member missing: timeline");
  }

  if (storeManifest === null) {
    violations.push("missing crates/koushi-store/Cargo.toml");
  } else {
    for (const dependency of [
      "koushi-core",
      "koushi-qa",
      "koushi-sdk",
      "matrix-sdk",
      "matrix-sdk-base",
      "matrix-sdk-ui",
      "tauri",
      "tokio",
      "keyring"
    ]) {
      if (manifestHasDependency(storeManifest, dependency)) {
        violations.push(`koushi-store has forbidden dependency: ${dependency}`);
      }
    }
  }

  const pureLeafForbiddenDependencies = [
    "koushi-core",
    "koushi-key",
    "koushi-protocol",
    "koushi-qa",
    "koushi-sdk",
    "koushi-store",
    "matrix-sdk",
    "matrix-sdk-base",
    "matrix-sdk-ui",
    "tauri",
    "tokio",
    "keyring",
    "tempfile",
    "rusqlite",
    "libc",
    "nix",
    "windows-sys"
  ];
  // #2899: the projection rules read protocol DTOs, which the other leaves may not.
  const projectionForbiddenDependencies = pureLeafForbiddenDependencies.filter(
    (dependency) => dependency !== "koushi-protocol"
  );
  for (const [leaf, manifest, forbidden] of [
    ["koushi-search", searchManifest, pureLeafForbiddenDependencies],
    ["koushi-media", mediaManifest, pureLeafForbiddenDependencies],
    ["koushi-core-projection", projectionManifest, projectionForbiddenDependencies],
    [
      "koushi-gpui-timeline",
      nativeTimelineManifest,
      [
        ...projectionForbiddenDependencies,
        "gpui",
        "gpui-kit",
        "koushi-gpui-bridge",
        "koushi-gpui-client"
      ]
    ]
  ]) {
    if (manifest === null) {
      violations.push(`missing Cargo.toml: ${leaf}`);
      continue;
    }
    for (const dependency of forbidden) {
      if (manifestHasDependency(manifest, dependency)) {
        violations.push(`${leaf} has forbidden dependency: ${dependency}`);
      }
    }
  }
  const pureLeafForbiddenTokens = ["matrix_sdk", "tauri::", "tokio::", "std::fs", "PathBuf"];
  for (const [leaf, sources] of [
    ["koushi-search", searchSources],
    ["koushi-media", mediaSources],
    ["koushi-core-projection", projectionSources],
    ["koushi-gpui-timeline", nativeTimelineSources]
  ]) {
    for (const [relativePath, source] of sources) {
      for (const token of pureLeafForbiddenTokens) {
        if (source.includes(token)) {
          violations.push(`${leaf} source contains forbidden token ${token}: ${relativePath}`);
        }
      }
    }
  }

  for (const required of [
    "pub enum CredentialStoreBackend",
    "pub struct CredentialVaultFile",
    "pub fn encrypt_envelope",
    "pub fn decrypt_envelope",
    "pub fn atomic_replace_file"
  ]) {
    if (!storeSources.some(([, source]) => source.includes(required))) {
      violations.push(`koushi-store definition missing: ${required}`);
    }
  }
  for (const required of ["pub struct ImageKind", "pub fn image_kind"]) {
    if (!mediaSources.some(([, source]) => source.includes(required))) {
      violations.push(`koushi-media definition missing: ${required}`);
    }
  }
  // #2899: one production implementation per projection rule.
  for (const [label, name] of [
    ["state delta", "build_state_delta"],
    ["event projection", "project_timeline_event_display_labels"],
    ["visibility rule", "timeline_item_is_hidden"]
  ]) {
    if (!projectionSources.some(([, source]) => source.includes(`pub fn ${name}`))) {
      violations.push(`koushi-core-projection definition missing: pub fn ${name}`);
    }
    for (const [relativePath, source] of coreSources) {
      if (new RegExp(`\\bfn\\s+${name}\\s*\\(`, "u").test(source)) {
        violations.push(`${label} implementation remains in Core: ${relativePath}`);
      }
    }
  }
  for (const definition of [
    "struct TimelineModel",
    "enum ListOp",
    "enum Link",
    "fn plain_html",
    "fn formatted_html",
    "fn link_formatted_html",
    "fn mark_unformatted_tex"
  ]) {
    if (!nativeTimelineSources.some(([, source]) => source.includes(`pub ${definition}`))) {
      violations.push(`koushi-gpui-timeline definition missing: pub ${definition}`);
    }
    for (const [relativePath, source] of nativeConsumerSources) {
      if (new RegExp(`\\b${definition}\\b`, "u").test(source)) {
        violations.push(`${definition} is defined outside koushi-gpui-timeline: ${relativePath}`);
      }
    }
  }
  if (fs.existsSync(path.join(root, "crates/koushi-core/src/cached_image.rs"))) {
    violations.push("cached image classifier remains in koushi-core");
  }
  for (const [relativePath, source] of coreSources) {
    if (/\bfn\s+\w*image_kind\s*\(/u.test(source)) {
      violations.push(`image kind classifier function remains in Core: ${relativePath}`);
    }
  }
  const renderableThumbnail = read(root, "crates/koushi-core/src/renderable_thumbnail.rs") ?? "";
  if (!renderableThumbnail.includes("koushi_media::image_kind")) {
    violations.push("Core renderable thumbnails must use koushi-media image_kind");
  }

  for (const [relativePath, source] of coreActorSources) {
    if (source.includes("crate::runtime")) {
      violations.push(`Core child source imports runtime internals: ${relativePath}`);
    }
    if (
      relativePath.includes("/account/")
      && /(?:RoomActor|TimelineManagerActor)::spawn/u.test(source)
    ) {
      violations.push(`Account source constructs a concrete child actor: ${relativePath}`);
    }
    if (/trait\s+ActorFactory|struct\s+GenericActor/u.test(source)) {
      violations.push(`generic actor framework introduced: ${relativePath}`);
    }
  }
  const composerLifecycle = read(root, "crates/koushi-core/src/composer_draft_lifecycle.rs") ?? "";
  const runtimeComposer = read(root, "crates/koushi-core/src/runtime/composer.rs") ?? "";
  const coreLib = read(root, "crates/koushi-core/src/lib.rs") ?? "";
  const coreRuntime = read(root, "crates/koushi-core/src/runtime.rs") ?? "";
  const commandPolicy = read(root, "crates/koushi-core/src/command_policy.rs") ?? "";
  for (const [owner, source, marker] of [
    ["composer lifecycle", composerLifecycle, "struct ForwardedComposerDraftPermit"],
    ["Core crate", coreLib, "const ACTOR_MESSAGE_QUEUE_CAPACITY"],
    ["command policy", commandPolicy, "fn space_member_forward_failure_action"]
  ]) {
    if (!source.includes(marker)) violations.push(`${owner} definition missing: ${marker}`);
  }
  for (const [formerOwner, source, marker] of [
    ["runtime composer", runtimeComposer, "struct ForwardedComposerDraftPermit"],
    ["runtime", coreRuntime, "const ACTOR_MESSAGE_QUEUE_CAPACITY"],
    ["runtime", coreRuntime, "fn space_member_forward_failure_action"]
  ]) {
    if (source.includes(marker)) violations.push(`${marker} remains in ${formerOwner}`);
  }
  if (fs.existsSync(path.join(root, "crates/koushi-core/src/room_key_recovery.rs"))) {
    violations.push("room-key recovery model remains at the Core crate root");
  }
  // The MCP message-action retry ledger is Core retry policy (#1681); the MCP
  // host owns only argument validation, the grant, and failure mapping.
  const directActionLedger =
    read(root, "crates/koushi-core/src/account/direct_action_ledger.rs") ?? "";
  if (!directActionLedger.includes("struct DirectActionLedger")) {
    violations.push("Core direct action ledger definition missing: struct DirectActionLedger");
  }
  for (const [relativePath, source] of rustSources(root, "crates/koushi-mcp-host/src")) {
    if (/\bActionLedger\b|\bLEDGER_TTL\b/u.test(source)) {
      violations.push(`MCP host defines a message-action retry ledger: ${relativePath}`);
    }
  }
  const recoveryModel = read(root, "crates/koushi-core/src/timeline/recovery_model.rs") ?? "";
  if (!recoveryModel.includes("pub struct RecoveryOperation")) {
    violations.push("timeline recovery model owner is missing RecoveryOperation");
  }
  for (const featurePath of [
    "crates/koushi-core/src/scheduled_send.rs",
    "crates/koushi-core/src/account/scheduled_send.rs",
    "crates/koushi-core/src/runtime/scheduled_send.rs",
    "crates/koushi-core/src/store/scheduled_sends.rs",
    "crates/koushi-core/src/composer_draft_lifecycle.rs",
    "crates/koushi-core/src/runtime/composer.rs",
    "crates/koushi-core/src/timeline/composer.rs",
    "crates/koushi-core/src/store/composer_drafts.rs",
    "crates/koushi-core/src/runtime/navigation.rs",
    "crates/koushi-core/src/timeline/navigation.rs",
    "crates/koushi-core/src/store/navigation.rs"
  ]) {
    if (!fs.existsSync(path.join(root, featurePath))) {
      violations.push(`owner-local feature layer missing: ${featurePath}`);
    }
  }

  if (testkitManifest === null) {
    violations.push("missing crates/koushi-core-testkit/Cargo.toml");
  } else {
    if (!/^publish\s*=\s*false$/mu.test(testkitManifest)) {
      violations.push("koushi-core-testkit must be publish-disabled");
    }
    if (
      /^\s*\[(?:(?:build-)?dependencies(?:\.[^\]]+)?|target\.[^\]]+\.(?:build-)?dependencies)\]\s*(?:#.*)?$/mu.test(
        testkitManifest
      )
    ) {
      violations.push("koushi-core-testkit must use dev-dependencies only");
    }
    if (
      !/^koushi-core\s*=\s*\{[^}]*features\s*=\s*\[\s*"test-hooks"\s*\][^}]*\}/mu.test(
        testkitManifest
      )
    ) {
      violations.push("koushi-core-testkit must enable koushi-core/test-hooks");
    }
  }
  if (/^koushi-core\s*=\s*\{[^}]*path\s*=\s*"\."[^}]*\}/mu.test(coreManifest)) {
    violations.push("koushi-core must not self-depend for test hooks");
  }
  for (const [owner, manifest] of [
    ["koushi-core", coreManifest],
    ["koushi-qa", qaManifest],
    ["koushi-store", storeManifest ?? ""]
  ]) {
    if (manifestHasDependency(manifest, "koushi-core-testkit")) {
      violations.push(`${owner} must not depend on koushi-core-testkit`);
    }
  }
  if (!fs.existsSync(path.join(root, "crates/koushi-core-testkit/tests/support/mod.rs"))) {
    violations.push("shared Core integration support missing from koushi-core-testkit");
  }
  if (fs.existsSync(path.join(root, "crates/koushi-core/tests/support"))) {
    violations.push("shared integration support remains in koushi-core");
  }
  for (const target of testkitTargets) {
    if (!fs.existsSync(path.join(root, "crates/koushi-core-testkit/tests", target))) {
      violations.push(`koushi-core-testkit target missing: ${target}`);
    }
    if (fs.existsSync(path.join(root, "crates/koushi-core/tests", target))) {
      violations.push(`moved integration target remains in koushi-core: ${target}`);
    }
  }
  for (const target of coreLocalIntegrationTargets) {
    if (!fs.existsSync(path.join(root, "crates/koushi-core/tests", target))) {
      violations.push(`Core-local integration target missing: ${target}`);
    }
    if (fs.existsSync(path.join(root, "crates/koushi-core-testkit/tests", target))) {
      violations.push(`Core-local integration target moved unnecessarily: ${target}`);
    }
  }
  const coreTargets = directRustFiles(root, "crates/koushi-core/tests");
  if (JSON.stringify(coreTargets) !== JSON.stringify([...coreLocalIntegrationTargets].sort())) {
    violations.push("unexpected Rust integration target set in koushi-core");
  }
  const movedTargets = directRustFiles(root, "crates/koushi-core-testkit/tests");
  if (JSON.stringify(movedTargets) !== JSON.stringify([...testkitTargets].sort())) {
    violations.push("unexpected Rust integration target set in koushi-core-testkit");
  }
  if (!ciRunsCoreTestkit(ci)) {
    violations.push("CI must run koushi-core-testkit");
  }

  if (!manifestHasDependency(coreManifest, "koushi-store")) {
    violations.push("koushi-core must depend on koushi-store");
  }
  if (manifestHasDependency(coreManifest, "chacha20poly1305")) {
    violations.push("koushi-core still depends on chacha20poly1305");
  }
  if (!coreManifest.includes('"koushi-store/test-hooks"')) {
    violations.push("koushi-core test-hooks must enable koushi-store/test-hooks");
  }

  const joinedCore = coreSources.map(([, source]) => source).join("\n");
  if (!joinedCore.includes("pub struct StoreActor")) {
    violations.push("StoreActor must remain in koushi-core");
  }
  for (const [relativePath, source] of coreSources) {
    for (const token of [
      "pub enum CredentialStoreBackend",
      "pub struct CredentialVaultFile",
      "use chacha20poly1305",
      "fn encrypt_read_state_outbox_payload",
      "fn decrypt_read_state_payload",
      "fn atomic_replace_file"
    ]) {
      if (source.includes(token)) {
        violations.push(`moved persistence implementation remains in Core (${token}): ${relativePath}`);
      }
    }
    for (const token of [
      '#[cfg(feature = "test-hooks")]',
      '#[cfg(not(feature = "test-hooks"))]',
      '#[cfg(all(test, feature = "test-hooks"))]'
    ]) {
      if (source.includes(token)) {
        violations.push(`Core test-hook cfg excludes unit tests (${token}): ${relativePath}`);
      }
    }
  }

  if (!manifestHasDependency(qaManifest, "koushi-store")) {
    violations.push("koushi-qa must depend directly on koushi-store");
  }
  if (!qaManifest.includes('"koushi-store/test-hooks"')) {
    violations.push("koushi-qa qa-bin must enable koushi-store/test-hooks");
  }
  for (const [relativePath, source] of qaSources) {
    if (source.includes("koushi_core::store::resolved_credential_backend_is_file_dir")) {
      violations.push(`koushi-qa uses removed Core credential probe: ${relativePath}`);
    }
  }

  return violations;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const violations = findLeafCrateBoundaryViolations(repositoryRoot);
  if (violations.length === 0) {
    console.log("leaf crate boundaries ok");
  } else {
    console.error("leaf crate boundary violations:");
    for (const violation of violations) console.error(`- ${violation}`);
    process.exitCode = 1;
  }
}
