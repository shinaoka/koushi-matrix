# Koushi desktop release runbook

This is the canonical procedure for publishing Koushi desktop installers. The
release automation lives in
[`release-desktop.yml`](../../.github/workflows/release-desktop.yml).

## Invoke the release skill

Start the agent at the repository root, then invoke the project skill:

| Agent | Invocation |
| --- | --- |
| Codex | `$koushi-release` |
| Claude Code | `/koushi-release` |
| OpenCode | `/koushi-release` |
| Pi | `/skill:koushi-release` |

The shared Agent Skills entry point is
[`../../.agents/skills/koushi-release/SKILL.md`](../../.agents/skills/koushi-release/SKILL.md).
Claude Code and OpenCode have equivalent discovery entry points under
`.claude/skills` and `.opencode/skills`, respectively.

## Release contract

- A release starts with an explicit SemVer target such as `0.2.0` or
  `0.2.0-beta.1`.
- The version must increase and must match in every version file:
  - `apps/desktop/package.json`
  - `apps/desktop/package-lock.json` (the root `version` and `packages[""].version`)
  - `apps/desktop/src-tauri/tauri.conf.json`
  - `apps/desktop/src-tauri/Cargo.toml`
  - `Cargo.lock` (the `koushi-desktop` package entry)
- The lockfiles are part of the release change, not incidental artifacts. A
  stale lockfile entry is rewritten by the next `cargo` command or
  `npm install` on any later branch, so a release that skips it lands its
  version bump in an unrelated PR. v0.11.1 shipped with `Cargo.lock` still on
  `0.11.0`; #955 had to carry the repair. `npm ci` does not validate the npm
  lockfile's root version, so `apps/desktop/package-lock.json` silently lagged
  the manifests through v0.18.0 and v0.19.0 until #1137.
- `node scripts/desktop-release-version.mjs` enforces this on every PR, not
  only release PRs. Its `VERSION_FILES` table is the single list of version
  files: the check, the `--set` rewrite, and this runbook follow it. The script
  also fails when any other tracked file declares the desktop package's version
  (a `koushi-desktop` npm or Cargo manifest or lockfile, or a desktop Tauri
  config with a `version` key) without being listed there, so a newly added
  version-bearing file cannot drift unnoticed.
- Do not create `v<version>` manually. The publish job creates the tag only
  after every required artifact passes its gates.
- The macOS arm64 artifact must be Developer ID signed, notarized, stapled,
  and accepted by Gatekeeper. Koushi v0.1.0 was the final release to include
  an Intel Mac artifact.
- `xcrun stapler` reads the accepted ticket from Apple's CloudKit
  ticket-delivery service, which can lose the connection or answer
  inconsistently while an accepted ticket propagates. The verification step
  retries only the `stapler staple` and `stapler validate` calls, with bounded
  backoff (15s, 30s, 60s, 120s, 120s). The last attempt still decides the gate:
  every signature, ticket, checksum, and Gatekeeper assertion runs unchanged,
  and a failure after the final attempt still fails the job.
- Tauri (2.12.1) staples the notarized app with `xcrun stapler staple` but
  ignores its exit status and output, then packs that app into the DMG and the
  updater archive. v0.29.0's first two release runs shipped an unstapled app
  into the DMG this way and failed the verification gate. For a signed build
  with notarization credentials, `scripts/desktop-build-dmg.mjs` therefore puts
  `scripts/macos/xcrun` first on `PATH`: it retries `stapler staple` and
  `stapler validate` with the same backoff, logs every attempt (printed by the
  build script, since Tauri hides it), and passes all other `xcrun` calls
  through unchanged. After Tauri finishes, the build script validates the
  app's stapled ticket and fails the build if it is missing. Retire the shim
  once the pinned Tauri CLI checks the staple result itself.
- The Windows x64 NSIS installer remains explicitly unsigned until a Windows
  certificate and signing gate are approved.
- The Windows installer requires WebView2 `155.0.4283.45` or newer and invokes
  the Evergreen bootstrapper when the installed runtime is older.
- The Windows signing preparation is tracked in the [draft code signing
  policy](../security/code-signing-policy.md); this draft does not make the
  current unsigned artifact signed or approved for public distribution.
- The Windows build entry point supports `--build-only` for producing the main
  executable and `--bundle-only --signed-input` for rebuilding the NSIS
  installer after an external signing step. The public release workflow does
  not use those signing stages until the provider and protected CI gate are
  approved.
- Every package bundles the `koushi-mcp` launcher and the `koushi` CLI (#1651, #1944). The build scripts
  build it for the release target, stage it as
  `apps/desktop/src-tauri/binaries/<binary>-<target>[.exe]`, and pass
  `bundle.externalBin` through `--config`; `tauri.conf.json` never lists it, so
  plain cargo builds need no staged file. On macOS it is signed and notarized
  with the app at `Contents/MacOS/koushi-mcp` and `Contents/MacOS/koushi`,
  and the DMG script fails if either is missing. A future Windows `--signed-input` flow must sign
  `koushi-mcp.exe` and `koushi.exe` as well as `koushi-desktop.exe`; the `--bundle-only` stage
  requires both executables staged by the build stage.
- The Linux x64 AppImage, deb, RPM, and pacman packages are unsigned; users verify
  the adjacent SHA-256 files. Credentials use the freedesktop Secret Service
  (GNOME Keyring / KWallet) via the `koushi-desktop` service.
- High or critical npm vulnerabilities stop the release.
- Never expose GitHub Environment secrets or copy signing material into the
  repository, logs, release notes, or artifacts.

### Shared Tauri updater signing key (macOS and Windows)

macOS and Windows **share the same existing Tauri updater signing keypair**
(#1335). Do not create a per-OS updater keypair, and do not rotate or replace
this key without a separately approved migration plan that preserves update
compatibility for already-installed macOS and Windows clients.

- **Single build-time pubkey path:** `apps/desktop/src-tauri/tauri.conf.json`
  and platform overrides carry no hardcoded `plugins.updater.pubkey`. Both
  `scripts/desktop-build-dmg.mjs` and `scripts/desktop-build-windows.mjs` inject
  `KOUSHI_UPDATER_PUBLIC_KEY` through the single shared helper
  `scripts/desktop-updater-config.mjs`, which matches the compile-time
  `option_env!("KOUSHI_UPDATER_PUBLIC_KEY")` read by the Rust updater plugin.
- **Protected GitHub Environments (least privilege):**
  - `release-macos` (required maintainer review, release-branch restrictions)
    owns Apple Developer ID / notarization secrets plus the updater variable
    `KOUSHI_UPDATER_PUBLIC_KEY` and secrets `TAURI_SIGNING_PRIVATE_KEY` and
    `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
  - `release-windows` (required maintainer review, release-branch restrictions,
    isolating Apple credentials from Windows runners) holds the same updater
    keypair under the exact same names: `KOUSHI_UPDATER_PUBLIC_KEY` (variable),
    `TAURI_SIGNING_PRIVATE_KEY` (secret), and
    `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (secret), loaded from the existing
    offline backup — never extracted or copied from another GitHub Environment.
    It also supplies the updater key to the Linux and Windows jobs of
    [`release-native.yml`](../../.github/workflows/release-native.yml), when
    that run has `linux` or `windows` on.
- **Fail-closed preflight and cross-platform guard:** Record the SHA-256 hex
  fingerprint of the trimmed shared public key once in the repository variable
  `KOUSHI_UPDATER_PUBLIC_KEY_SHA256` (or commit it in
  `apps/desktop/src-tauri/updater-pubkey.sha256`). Both `build-macos`
  (`--macos-signing`) and `build-windows` (`--windows-updater`) fail closed if
  the public key is missing, hardcoded/duplicated, or differs from the expected
  fingerprint, or if `TAURI_SIGNING_PRIVATE_KEY` or
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` is absent. Before creating a draft
  Release, `publish-release` also verifies that `build-macos` and
  `build-windows` produced identical public-key fingerprints.
- **Backup, ownership, and revocation:** Project maintainers listed in
  [code-signing-policy.md](../security/code-signing-policy.md#roles) hold the
  offline encrypted backup of the updater keypair. Never commit, log, or print
  the private key or password. If compromise is suspected, halt releases
  immediately under the [incident response
  policy](../security/code-signing-policy.md#incident-response), never silently
  replace published artifacts, and execute an approved key-migration plan.
- **Local no-key builds:** Normal local builds without signing material keep the
  macOS update adapter in `unsupported` and keep the Tauri client's Windows
  builds in notification-only mode (public Release notifications without
  download/install capability).
- **Distinct from Windows Authenticode (#1332):** Tauri updater signing
  (minisign) verifies update payloads and is separate from Windows Authenticode
  code signing. `Koushi-windows-x64-unsigned.exe` remains Authenticode-unsigned
  pending SignPath approval. The Windows release job runs
  `build:windows -- --updater` and requires both the NSIS `.exe` and matching
  `.exe.sig` (Tauri 2 uses the installer directly, not a legacy ZIP). Both
  `latest.json` and `latest-beta.json` contain `darwin-aarch64` and
  `windows-x86_64`; the moving beta Release carries both platform assets.

The pacman package (`Koushi-linux-x64-pacman.tar.gz` with its generated
`Koushi-linux-x64.PKGBUILD` and `.SRCINFO`) ships this marker itself, from
`apps/desktop/src-tauri/packaging/package-managed`. Distribution packagers who
repackage the other Linux artifacts (for example an AUR package built from the
`.deb`) install the empty marker file
`/usr/share/koushi-desktop/package-managed`. With the marker present the update
adapter reports `unsupported` with reason `package_managed`, selects no install
backend, makes no update request, and never spawns `pkexec`, `sudo`, `dpkg`, or
`rpm`; see overview "Desktop Application Updates".

## Prepare the release PR

1. Fetch `origin/main` and confirm the worktree state. Preserve unrelated user
   changes; do not discard or overwrite them.
2. Create a release branch from the current `origin/main`.
3. Rewrite every version file to the exact requested version:

   ```bash
   node scripts/desktop-release-version.mjs --set <version>
   git diff --stat
   ```

   The command edits only the version fields listed above and then runs the
   consistency and discovery checks. Do not change dependency versions unless
   that is separately required.
4. Confirm that neither lockfile carries a dependency change:

   ```bash
   git diff Cargo.lock apps/desktop/package-lock.json
   ```

   The diff must be the single `koushi-desktop` version line in `Cargo.lock`
   and the two root version lines in `package-lock.json`. If anything else
   changed, restore the lockfile and resolve that separately — a release PR
   does not carry a dependency update.
5. Run the local release checks from the repository root:

   ```bash
   npm --prefix apps/desktop run release:version:check
   npm --prefix apps/desktop audit --package-lock-only --omit=dev --audit-level=high
   npm --prefix apps/desktop run typecheck
   npm --prefix apps/desktop run lint
   npm --prefix apps/desktop test -- --run src/scripts/releaseConfiguration.test.ts
   git diff --check
   ```

   These preparation checks do not build installers, access signing
   credentials, or modify the macOS keychain. Packaging and signing happen in
   the protected workflow after merge.

6. Review the diff. The release-only PR should normally contain the three
   synchronized manifest changes plus the lockfile version lines from step 4,
   and no generated installer.
7. Commit, push, create the PR, make it ready for review, or merge only when the
   user has requested the corresponding external action.

## What happens after merge

A version-manifest change reaching `main` starts **Release desktop installers**.
The workflow:

1. validates synchronized SemVer and requires an increase over the previous
   `main` commit;
2. rejects an already-used release tag;
3. gates on the runtime lockfile and runtime-only npm audits and records the
   full-graph advisory ([environment](../agents/environment.md#npm-dependency-security-gate),
   #1965);
4. builds the macOS arm64 DMG and signed updater archive using the protected
   `release-macos` Environment;
5. verifies both apps' signatures, notarization tickets, stapling, and
   Gatekeeper trust;
6. builds the unsigned Windows x64 NSIS trial installer;
7. builds the unsigned Linux x64 AppImage, deb, RPM, and pacman packages; the
   pacman archive ships with the `PKGBUILD` and `.SRCINFO` generated for it,
   which download the archive from the release tag and pin its sha512;
8. creates SHA-256 files for every installer and updater archive;
9. creates `latest.json` and `latest-beta.json` from the verified archive
   signatures;
10. waits for all platform jobs, verifies the downloaded checksums, creates (or
    resumes an existing draft for the same commit and re-uploads its assets)
    a hidden draft Release with the platform installers and `latest.json`
    (`latest-beta.json` stays on the `latest-beta` channel Release only), and
    finally publishes it;
11. updates the moving `latest-beta` Release used by clients that include
    pre-release versions; stable releases keep that channel usable until the
    first pre-release is published.

No public partial release is created when a platform build or verification gate
fails.

After a stable (non-pre-release) Release is published, the **Publish website**
job rebuilds <https://shinaoka.github.io/koushi-matrix/> from that tag (see
[site/README.md](../../site/README.md)). It runs after publication, so a failure
there marks the workflow run red but does not affect the published Release; fix
the site and rerun **Publish website** manually.

## Monitor and verify

Find and follow the run:

```bash
gh run list --workflow release-desktop.yml --branch main --limit 5
gh run watch <run-id> --exit-status
```

After success, verify the release metadata:

```bash
gh release view "v<version>" \
  --json url,isDraft,isPrerelease,tagName,targetCommitish,assets
```

Confirm that the release contains every installer and its `.sha256`
file:

- `Koushi-macos-arm64.dmg`
- `Koushi-macos-arm64.app.tar.gz`
- `Koushi-macos-arm64.app.tar.gz.sig`
- `latest.json`
- `Koushi-windows-x64-unsigned.exe`
- `Koushi-windows-x64-unsigned.exe.sig`
- `Koushi-linux-x64.AppImage`
- `Koushi-linux-x64.deb`
- `Koushi-linux-x64.rpm`
- `Koushi-linux-x64-pacman.tar.gz`
- `Koushi-linux-x64.PKGBUILD`
- `Koushi-linux-x64.SRCINFO`

Stable download links:

- <https://github.com/shinaoka/koushi-matrix/releases/latest/download/Koushi-macos-arm64.dmg>
- <https://github.com/shinaoka/koushi-matrix/releases/latest/download/latest.json>
- <https://github.com/shinaoka/koushi-matrix/releases/latest/download/Koushi-windows-x64-unsigned.exe>
- <https://github.com/shinaoka/koushi-matrix/releases/latest/download/Koushi-linux-x64.AppImage>
- <https://github.com/shinaoka/koushi-matrix/releases/latest/download/Koushi-linux-x64.deb>
- <https://github.com/shinaoka/koushi-matrix/releases/latest/download/Koushi-linux-x64.rpm>

GitHub's `releases/latest` links select the latest full release, not a
prerelease. The desktop pre-release setting uses the moving `latest-beta`
Release, which is updated for every release. A release is a pre-release for
this purpose when its SemVer prerelease field is non-empty, such as
`0.10.0-alpha.1`, `0.10.0-beta.1`, or `0.10.0-rc.1`. Build metadata alone,
such as `0.10.0+nightly.1`, does not make a release a beta.

## Native client beta

The GPUI client that replaces the Tauri client (#2566) is released by hand, as a
pre-release, from [`release-native.yml`](../../.github/workflows/release-native.yml).
Each dispatch chooses its systems with the boolean inputs `macos` (on by
default), `linux`, `windows`, and `windows_feed` (all off by default):

| Input | System built and published |
| --- | --- |
| `macos` | macOS arm64, signed and notarized (on by default) |
| `linux` | Linux x64 AppImage, deb, RPM and pacman packages |
| `windows` | Windows x64 official client, assistant programs and signed updater installer |
| `windows_feed` | Add `windows-x86_64` to `latest-beta.json` (requires `windows=true`) |

It publishes only when every system selected for the release succeeded. The
Linux and Windows jobs are gated by `release-windows`; the macOS job is gated by
`release-macos`. Every release still needs the maintainer's explicit approval
of each environment the run uses before it is published. A run with no system
selected, or with `windows_feed=true` and `windows=false`, fails in `prepare`
before anything is built.

A missing system can be added to an already published same-version pre-release
from the same commit: start a new workflow dispatch from `main` (while `main`
still points at that commit) or from that release tag (once the owner
prerequisites below are in place), with only the missing system selected.
`prepare` requires the dispatched commit to be an ancestor of `origin/main`
(`git merge-base --is-ancestor "$GITHUB_SHA" origin/main`), accepts an existing
tag only when it points at that commit, and for a tag ref also requires an
existing published release for that tag targeting that commit. `publish-release`
adds only assets the release does not already have (never replacing published
assets); an asset that is already there must be byte-identical. To finish a
partial upload after a failed `publish-release` job, use **Re-run failed jobs**
on that workflow run so it reuses the already-built artifacts instead of
starting a new dispatch (a fresh build's installers and signatures are not
byte-identical to already-uploaded assets). It refuses a different commit or a
different asset with the same name. Raising the version requires selecting every
system already in the feed.

`latest-beta.json` is one feed, not one feed per system. It holds one entry for
every system that has a native beta, all at the same version. When a run builds
only some systems, the manifest step keeps an existing entry for another system
only when it has the same version, and refuses to publish a new version that
would drop an existing system. Thus a macOS-only run never drops or overwrites
an existing `windows-x86_64` entry, and to raise the version of the feed every
system already in it must be selected, and the manifest refuses a version older
than the current feed. A Windows entry moves every Windows installation that
includes pre-releases to the native client by itself, so it always goes in
last.

How to read `latest-beta.json`:

- Top-level `version` is the native client version shared by all platform
  entries; `pub_date` is when the manifest was written.
- `platforms` is keyed by updater target (`darwin-aarch64`, `linux-x86_64`,
  `windows-x86_64`, with Windows last). Each entry has `url` (the asset on this
  version's tagged pre-release) and `signature` (the minisign signature from the
  adjacent `.sig` asset).
- The release tag's target commit is the commit the entry was built from; each
  asset's SHA-256 is in the adjacent `<asset>.sha256` file on the same tagged
  pre-release. An entry is complete only when its version, commit, SHA-256 and
  signature all match the published asset.

Before the first one, a stable release of the Tauri client must be out that
passes over releases without a package for its system. Older Windows versions
that include pre-releases fail every check once the beta feed has no entry for
Windows, and then miss stable releases as well.

1. The version is that of `spikes/gpui-client/Cargo.toml`, repeated in the
   `Cargo.lock` next to it. It must be a pre-release, such as `0.43.0-beta.1`, of
   a version after the Tauri client's; `node scripts/native-release.mjs version`
   checks that. Raise it in a PR for every release.
2. Update [`native-beta.md`](native-beta.md), the text of the release.
3. After the merge, start the workflow from `main` and approve the
   `release-macos` environment when `macos` is on and `release-windows` when
   `linux` or `windows` is on:

   ```bash
   # macOS only (the default)
   gh workflow run release-native.yml --ref main

   # macOS, Linux and Windows downloads together (without adding Windows to latest-beta.json)
   gh workflow run release-native.yml --ref main -f linux=true -f windows=true

   # macOS, Linux and Windows including the windows-x86_64 entry in latest-beta.json
   gh workflow run release-native.yml --ref main -f linux=true -f windows=true -f windows_feed=true

   # Linux only, keeping the other systems' entries at the same version
   gh workflow run release-native.yml --ref main -f macos=false -f linux=true

   # Add Linux to an already published same-version pre-release (requires owner tag prerequisites below)
   gh workflow run release-native.yml --ref v0.43.0-beta.5 -f macos=false -f linux=true
   ```

   Dispatching from a tag is accepted only when the tag is the version's own
   release tag, its commit is on `origin/main`, and a published release already
   exists for that tag at that commit; a new release always starts from `main`.

   **Owner prerequisites for `--ref v<version>` tag dispatch:**
   - Configure an owner-only repository tag ruleset restricting creation,
     update and deletion of `v*` tags. Because a tag dispatch runs the workflow
     file from the tag itself, this ruleset is the real control.
   - Allow `v*` tags in the deployment policies of both the `release-macos` and
     `release-windows` GitHub Environments (which otherwise list only branches
     and reject tag dispatches at the build jobs).
   - Until both prerequisites are configured by the repository owner, dispatch
     from `--ref main` only.

It signs, notarizes and checks macOS the same way as above, builds the selected
systems, publishes the pre-release with their assets, and then puts
`latest-beta.json` on the `latest-beta` Release. When the feed includes
`darwin-aarch64`, every Mac that includes pre-releases is offered the native
client. A later release of the Tauri client leaves that feed alone; its clients
still read `latest.json`.

`spikes/gpui-client/scripts/release-macos.sh --dry-run` rehearses the packaging
with a throwaway updater key and without Apple. Do not open its result on a
computer whose Koushi data is in use.

### Linux x64 (off by default)

The workflow input `linux` is `false` unless you set it. The Linux job is then
skipped and this run publishes no Linux assets; an existing same-version
`linux-x86_64` entry in `latest-beta.json` is preserved. A Linux-only dispatch
uses `-f macos=false -f linux=true`; on an existing release it adds the Linux
assets for the same commit and version. Do not switch it on before the
notifications that
[#2660](https://github.com/shinaoka/koushi-matrix/issues/2660) requires for the
first Linux beta are in, so that a Mac beta never waits for them.

To publish Linux as well:

1. In the release PR, announce it in [`native-beta.md`](native-beta.md) and the
   `README.md`: Linux x64 (Ubuntu 22.04 baseline), installed and updated by hand,
   no in-app updates.
2. Start the workflow with the input on, and approve `release-macos` and
   `release-windows`. The latter supplies the same updater key to the Linux job;
   it does not build a Windows beta.

   ```bash
   gh workflow run release-native.yml --ref main -f linux=true
   ```

The release then includes the AppImage, deb, RPM and installable Arch Linux
`koushi-matrix-bin-*.pkg.tar.zst`, plus the matching pacman archive, PKGBUILD
and SRCINFO listed below. Each download has a SHA-256 file. Only the signed
AppImage goes into the Linux updater feed. The release and rehearsal use the
same offline Arch builder. The publish job checks the complete Linux set and
its checksums before creating or resuming a draft.

A failed Linux build stops the whole publication,
the Mac one included. A run with `linux` off refuses to resume a draft that
already has Linux files.

For the Linux rehearsal (#2660), use a disposable Ubuntu 22.04 x64 container
without GitHub or production signing credentials. Build the official client
and helpers with the workflow's Cargo commands. Stage the pinned downloads
and npm dependencies, then disable networking. Generate a throwaway Tauri
keypair in a private temporary directory; use its public-key fingerprint for
preflight. Use the workflow's package, sign/verify, and manifest commands with
`target/release`, `runtime-x86_64`, `release-assets`, and `latest-beta.json`
unchanged, with `PUBLISH_LINUX=true`. Use a synthetic macOS signature input and a dummy repository for
manifest generation; do not run the upload or publish steps. Delete the
throwaway key afterwards.

The `0.43.0-beta.2` rehearsal produced `Koushi-linux-x64.AppImage` and
`Koushi-linux-x64.deb`; both checksums and the AppImage's minisign verification
passed. `latest-beta.json` contained `darwin-aarch64` (fixture) and
`linux-x86_64`; the latter matched the packaged AppImage URL and signature.
This did not test macOS signing or Linux installation and launch.

### Windows x64 (off by default, feed entry gated by `windows_feed`)

The workflow inputs `windows` and `windows_feed` are `false` unless you set
them. When `windows=true`, the job is gated by `release-windows`, builds the
official client and the assistant programs (`koushi-mcp.exe` and `koushi.exe`),
installs pinned NSIS (`nsis.install` `3.13.0`) on `windows-2025` if `makensis`
is not on `PATH`, builds the unsigned per-user installer
(`Koushi-windows-x64-unsigned.exe`) via
`spikes/gpui-client/scripts/release-windows.mjs`, signs it with the shared
updater key and verifies the signature against `KOUSHI_UPDATER_PUBLIC_KEY`. It
uploads the installer, the executables and their SHA-256 files. The native
client keeps the Tauri client out; across Windows login sessions it only looks
once, when it starts, so a Tauri client that the same user starts later in
another session is not kept out.

Leaving `windows_feed=false` publishes the Windows downloads on the GitHub
pre-release without adding `windows-x86_64` to `latest-beta.json` (and a
Windows-only run with `-f macos=false -f windows=true` leaves `latest-beta.json`
untouched). Setting `-f windows=true -f windows_feed=true` writes the
`windows-x86_64` entry into `latest-beta.json` last; once it is in the feed,
every Windows installation that includes pre-releases moves to the native
client by itself, so do not enable `windows_feed` before the installer takeover
and update tests required by
[#2660](https://github.com/shinaoka/koushi-matrix/issues/2660) are in. Later
native Windows updates are installed in the client from the same signed feed;
the installer stays unsigned and the updater signature is required. Once
`windows-x86_64` is in the feed, raising the version requires `windows=true`
and `windows_feed=true` so the entry is never dropped. A failed Windows build
stops the whole publication, as a failed Linux build does. Every release still
needs the maintainer's explicit approval before it is published.

The `windows-update` row in `native-client.yml` builds a previous and the
current beta with a throwaway updater key, installs the previous one, serves a
local signed feed, updates inside the client, checks the relaunched version and
kept profile and settings, and checks that a wrong-key feed is refused. It
never uses production keys or repository secrets.

Going back to the stable Tauri client: the 0.42.6 installer is built with
`allowDowngrades: false`, so it refuses a silent, passive or update install over
the native beta. Uninstall the native beta first (its uninstaller keeps the
data folder and credential entries), then run the stable installer; or run the
stable installer interactively and choose "Uninstall before installing". The
Windows install check in `native-client.yml` runs the 0.42.6 installer over the
beta, checks that it refuses and leaves the beta intact, and checks the way
back after uninstalling the beta with the data kept.

## Native client Linux packaging rehearsal (#2660)

[Rehearse native Linux packages](../../.github/workflows/native-linux-packages.yml)
runs on PRs that change packaging or build inputs for the client and its
helpers. It also supports manual dispatch. It builds the official client and
both helpers on Ubuntu 22.04, the existing Tauri Linux release baseline.
The regular [native client CI](../../.github/workflows/native-client.yml)
uses Ubuntu 24.04.

The rehearsal saves unsigned x64 AppImage, deb, RPM and pacman packages with
their SHA-256 files as a seven-day workflow artifact. The AppImage uses the
host's desktop libraries. Neither the release nor the updater feed changes.

### Oldest supported Linux distribution

The oldest supported distribution is **Ubuntu 22.04 LTS (glibc 2.35)**, the
image the Linux release and rehearsal build on and the same baseline as the
Tauri client. The Rust 1.100.0 toolchain itself only needs glibc 2.17, so the
release image, not the compiler, sets the floor. The rehearsal's
`test-linux-packages.sh` checks every shipped ELF against glibc 2.35; the
release workflow builds on Ubuntu 22.04 but does not run that script, checking
package metadata, contents, checksums and the binaries with `verify-linux.sh`.
An RPM distribution therefore needs glibc 2.35 or newer (RHEL 9, with glibc
2.34, is too old). The packages
keep the Tauri client's package names, desktop entry, icon and scheme names,
and put `koushi-desktop`, `koushi-mcp` and `koushi` in `/usr/bin`; none
depends on WebKitGTK or GTK.

The pacman build uses Arch Linux makepkg offline. It produces
`Koushi-linux-x64-pacman.tar.gz`, the matching `Koushi-linux-x64.PKGBUILD` and
`Koushi-linux-x64.SRCINFO`, and a ready-to-install
`koushi-matrix-bin-*.pkg.tar.zst`. The recipe pins the archive by SHA-512.
Only the pacman package includes the package-managed marker. Its prerelease
version (for example `0.43.0beta.2-1`) sorts before the final version.

To build just the GPUI pacman package on Arch Linux, run the following
from the repository root with a new output directory. This path uses
`base-devel` and the native build dependencies. It needs neither Debian
tools nor an AppImage runtime. The existing Tauri scripts are unchanged.

```bash
(cd spikes/gpui-client && KACHE_EXPLAIN_MISS=1 cargo build --release --locked -p koushi-gpui-client --features official)
KACHE_EXPLAIN_MISS=1 cargo build --release --locked -p koushi-mcp --bins
spikes/gpui-client/scripts/release-linux.sh --pacman-only "${CARGO_TARGET_DIR:-target}/release" pacman-assets
```

The job extracts all four packages and checks their contents. In a disposable
dpkg root it unpacks the released 0.42.6 deb, replaces it with the native deb,
then restores 0.42.6, comparing the installed files with the package contents
at each step; an RPM root does the same with the released 0.42.6 RPM,
comparing the installed file list and checking the installed files' contents
and metadata with `rpm -V --nodeps`. That check covers file replacement only:
it does not configure dependencies or start either client. The smoke job
installs the native deb, starts it, then installs the released 0.42.6 deb over
it and starts the installed Tauri client. Never run the official build against
a profile in use.

Before publishing, follow [#2660](https://github.com/shinaoka/koushi-matrix/issues/2660)
for client exclusion, synthetic account takeover and rollback, installation
and startup, browser sign-in, notifications and maintainer approval. Linux
updates remain manual.

## Failure recovery

Inspect the failed jobs first:

```bash
gh run view <run-id> --log-failed
```

- If a build or verification job failed before publication, fix the cause in a
  new PR. If that PR does not change a version manifest, start the corrected
  workflow manually from `main`:

  ```bash
  gh workflow run release-desktop.yml --ref main
  ```

- If draft creation succeeded and only the final publish step failed, rerun the
  failed job from the same workflow run so the successful build jobs and draft
  remain intact.
- A `stapler` failure that names CloudKit in its output (`.../ticket-delivery/...`,
  `CloudKit's response is inconsistent`, exit code 65 or 68) is a ticket lookup
  that lost its connection, not a signing defect. The job already retries that
  lookup; if the gate still failed, rerun the failed job instead of touching
  signing material or weakening the verification. `Koushi.app does not have a
  ticket stapled to it` from the DMG's app means the build-time staple failed;
  read the build step's `xcrun stapler attempts` log.
- Do not delete or recreate a draft, tag, or published Release without explicit
  authorization and a verified target. Those operations can break stable links
  or make an existing version ambiguous.
- Do not bypass a vulnerability, signing, notarization, checksum, or
  all-platform gate merely to obtain an installer.
- Never replace a published artifact in place. Correct a released defect with a
  newer patch version.

## Pre-merge Windows updater packaging trial

To validate updater packaging on a branch without production keys or publishing:

```bash
gh workflow run build-windows.yml --repo shinaoka/koushi-matrix --ref YOUR_BRANCH -f updater_validation=true
```

This optional mode creates disposable signing keys, builds the NSIS updater,
verifies its signature using pinned official minisign, and rejects a tampered
installer and a different public key. It uploads no artifacts and never changes
a release or tag. Success requires all tokens documented in the
[QA lane contract](../agents/qa-lanes.md#windows-updater-packaging-validation).
Signer/build output is withheld and temporary keys/logs are deleted even on
failure. This proves the packaging path; production-key matching remains part
of the protected release workflow.
