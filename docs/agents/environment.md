# Agent Environment Setup

Machine-level setup for this repository: toolchains, submodule, local homeserver
binaries, CI maintenance, build reuse, containers, and signed release builds. Read
[AGENTS.md](../../AGENTS.md) first for the current QA contract; failure symptoms
live in [troubleshooting.md](troubleshooting.md).

## Matrix SDK submodule

The policy is
[engineering rules Build item 1](../policies/engineering-rules.md#build-dependencies-qa-gates).
After updating or switching worktrees, initialize the exact gitlink and run the
guard before compiling:

```bash
git submodule update --init --recursive vendor/matrix-rust-sdk
node scripts/check-sdk-submodule.mjs
```

If the guard rejects `Cargo.toml`, restore the five exact submodule path
dependencies. If it rejects submodule status, update the checkout to the
recorded gitlink; do not work around the failure by adding a remote SDK
revision.

### Following upstream

The fork (`shinaoka/matrix-rust-sdk-work`) follows upstream
`matrix-org/matrix-rust-sdk` `main`, not only its releases:

- **Every other day**, merge upstream `main` into the fork and move the gitlink
  through a normal koushi PR. `.github/workflows/sdk-upstream-main-check.yml`
  measures the lag on the same cadence and keeps one open `sdk-update` issue
  with the upstream range, the fork-only commit count and the crates touched;
  it closes the issue once the gitlink contains upstream `main`.
- **Security advisories pre-empt the schedule.**
  `.github/workflows/sdk-security-advisory-check.yml` runs hourly and opens one
  `security` issue per advisory (ids in the title) that affects a pinned
  `matrix-sdk*`, `ruma*` or `vodozemac` version in the root `Cargo.lock`. How to
  fix it depends on where that crate comes from: read the crate's
  `[[package]]` block in `Cargo.lock` and its `source` line.
  - **No `source` line, or `source = "git+..."`** — the crate is built from the
    fork. Its version can trail unreleased upstream fixes, so first check
    whether the pinned commit already carries the fix; if not, sync now and
    move the gitlink as described below. A `git+` crate (`ruma`) is also
    revision-pinned in the fork's `Cargo.toml`, so that revision has to move
    too.
  - **`source = "registry+..."`** — the crate comes from crates.io. Raise the
    lock entry alone, for example
    `cargo update -p vodozemac --precise 0.11.2`. No fork merge, gitlink move or
    submodule change is involved, and the every-other-day sync is not
    pre-empted.

To sync, in a fork checkout on a branch from the fork's `main`:

```bash
git remote add upstream https://github.com/matrix-org/matrix-rust-sdk.git  # once
git fetch upstream main
git merge upstream/main
```

Merge rather than rebase, so earlier gitlinks stay reachable on the fork.
To see what the fork itself changes, run `scripts/sdk-fork-delta.mjs`: the two
histories can have several merge bases, and a diff against the one that
`git merge-base` prints then counts upstream changes too.
Resolve each conflict toward upstream: keep a fork change only while it is
still indispensable under
[engineering rules Build item 1](../policies/engineering-rules.md#build-dependencies-qa-gates),
drop it when upstream now covers the need, and update
`docs/upstream/matrix-rust-sdk-feedback.md` either way. Land the merge through
a fork PR, then in a koushi worktree move `vendor/matrix-rust-sdk` to it, refresh
`Cargo.lock` if resolution changed, run `node scripts/check-sdk-submodule.mjs`
and the Rust gates, and open the PR. Its CI is the evidence for the bump.

## Local homeserver binaries

Local homeserver QA runners resolve `tuwunel` from the child process `PATH`;
they do not maintain a separate absolute-path probe list. Prepend local QA
binary directories before running headless or local GUI lanes.

The canonical durable search-path list lives in
[docs/qa/headless-basic-operations.md](../qa/headless-basic-operations.md#local-homeserver-binary-search-path);
keep this operational note in sync when changing it.

Search path list for local homeserver binaries:

- Host fast lane, preferred: `/tmp/koushi-desktop-local-qa-bin`
- Host fallback/test binaries: `/tmp/koushi-desktop-local-qa-bin-test`
- Docker lane: `/usr/local/bin` inside the committed Linux GUI image
- Windows/manual equivalent: `%TEMP%\koushi-desktop-local-qa-bin` or another
  synthetic, ignored QA bin directory prepended to `PATH`
- Existing user/system `PATH` entries after the QA bin directories

POSIX host example and verification:

```bash
export PATH=/tmp/koushi-desktop-local-qa-bin:/tmp/koushi-desktop-local-qa-bin-test:$PATH
tuwunel --version
```

`/tmp` is swept periodically on this host, so re-stage the binaries after a
sweep rather than assuming the directory survives.

Installing Tuwunel from source with `cargo install --git` must set
`RUMA_UNSTABLE_EXHAUSTIVE_TYPES=1`. Without it, Ruma marks many public API
structs as non-exhaustive and the homeserver fails to compile with `E0639:
cannot create non-exhaustive struct using struct expression`. On macOS, install
Tuwunel with `--no-default-features` unless a Linux-oriented build profile is
intentional: the default feature set includes deployment features such as
`systemd`/`io_uring` that are not useful for local desktop QA.

Synapse fixtures run as the invoking POSIX UID/GID, so retained data under
`.local-secrets/headless-local-qa/` can be edited or removed without elevation.
The generated image entrypoint is executable by that numeric identity. Existing
fixtures created by older runners may still have foreign ownership; the runner
does not recursively change the checkout or delete retained fixtures.

## Local gates

Enable the repo pre-commit hook once per clone: `git config core.hooksPath
.githooks`. It runs the secret scan on staged files
(`scripts/desktop-secret-scan.mjs --staged`).

Gate commands (from `apps/desktop`):

- `npm run qa:secret-scan`
- `npm run qa:release-gates` — structural credential-gate check plus `cargo
  check --release`. The compile step is slow on a cold target dir; use `node
  ../../scripts/desktop-release-gate-check.mjs --no-compile` for the quick
  structural pass.
- `npm run lint` — includes the IME text-input inventory gate.

Hosted CI runs via `.github/workflows/ci.yml` on every pull request; these same
gates also run locally and in `release:preflight`. Keep the local gates green
before pushing so CI confirms rather than discovers. See
[verification.md](verification.md#what-ci-actually-gates) for the job list.

## npm dependency security gate

Two audits gate a build and one is recorded. The runtime graph gates, because it
is what ships; the full graph is recorded while a development-only advisory has
no fixed release (spec item 4, #1965).

Before running any npm-backed build, validate the checked-in runtime lockfile
against the current npm advisory database:

```bash
npm --prefix apps/desktop audit --package-lock-only --omit=dev --audit-level=high
```

If npm reports any `high` or `critical` vulnerability there, stop before running
`npm run build`, Tauri, a DMG build, or any other packaging command. Do not waive
the finding and do not use `npm audit fix --force`. Resolve the vulnerable
dependency to a compatible fixed version in `apps/desktop/package-lock.json`,
then recreate the local dependency tree and verify both graphs:

```bash
npm --prefix apps/desktop ci
npm --prefix apps/desktop audit --audit-level=high           # recorded, not gating
npm --prefix apps/desktop audit --omit=dev --audit-level=high  # gating
```

The lockfile is the reproducible security boundary: changing only an existing
`node_modules` tree is not a fix. Commit dependency-security changes on an
isolated branch so other developers and `origin/main` are unaffected until the
change is reviewed and merged.

The full-graph audit is non-blocking only for advisories the pinning spec's item
4 names. That limit is a rule on the reviewer, not on the workflow:
`continue-on-error` lets every future full-graph high through. The threshold
stays `--audit-level=high` - do not raise it to `critical` or swallow the step
silently, either of which would hide every future high in the whole graph
forever. Release workflows run it with `continue-on-error: true`, so the failing
step and its advisory list appear in the run without stopping it. While the
exception is open, report a new finding to the maintainer as soon as it appears
and re-resolve it when an upstream fix ships; #1965 tracks the return to gating.
`picomatch` `<=4.0.7` (`GHSA-fc5q-39xc-vjpf`, reached only through `vite`,
`tinyglobby`, `fdir` and `@typescript-eslint`) is the advisory covered today.

### Dependency warning maintenance

The desktop package pins KaTeX to `0.18.10`: `0.18.11` was deprecated by its
publisher for accidental breaking changes. Update the matching vendored history
export assets and `THIRD_PARTY_NOTICES.md` together with the npm dependency;
`src/i18n/katexVendor.test.ts` checks the version and offline font references.

WebdriverIO stays on the 9.x line. Its Cheerio dependency uses an explicit
`encoding-sniffer` override to replace deprecated `whatwg-encoding`, and
`@wdio/config` uses a scoped `glob` override to a maintained release. Recheck
buffer/stream decoding and config file matching when changing these overrides,
and remove them when the parent dependencies support the maintained versions.

`package.json` explicitly denies Edge and Firefox driver install scripts through
npm's `allowScripts` setting. The Linux GUI lane uses the separately provisioned
Tauri/WebKit drivers; it does not need those automatic browser downloads.

## CI maintenance

The required Rust jobs use the repository's `[profile.ci]` profile. It inherits
the test profile, keeps debug assertions and overflow checks enabled, and sets
`debug = 0`, `incremental = false`, and symbol stripping for reproducible
hosted builds. Local `dev` and production `release` behavior is unchanged.

Every job that sets `CARGO_TARGET_DIR` gives the rust-cache action the matching
workspace mapping (`. -> target-ci`, `. -> target-macos-check`, or
`. -> target-windows-overlay`). The scheduled flake probe uses the same
explicit mapping. The primary Rust job's cache report fails closed when
rust-cache claims an exact hit but representative registry and git dependency
artifacts (`tokio`, `serde`, `ruma`) are absent from `target-ci/ci/deps`, or
when the SDK cache claims a hit without SDK fingerprints and artifacts. The
workspace metrics step records total and vendored-SDK `Compiling` lines and test
totals, so a restored archive that Cargo does not reuse is visible.

rust-cache prunes path dependencies under the repository root, so the vendored
Matrix SDK has its own exact-keyed artifact cache. Cargo judges path
dependencies by source mtime and checkout stamps every file with the current
time, so the job first normalizes the SDK's tracked sources to a fixed old
mtime. This is safe only because the key pins the SDK gitlink, the lockfile,
every workspace manifest, `ci.yml`, the profile, and the rustc release; a
different feature set still selects a different fingerprint hash. The CI key
reads that release from `rustc -vV` in the job, where rustup resolves it from
`rust-toolchain.toml`, so a toolchain bump rekeys it automatically. A
toolchain bump still edits, together with `rust-toolchain.toml`, every
`dtolnay/rust-toolchain@<version>` reference and step name in `ci.yml` and
`release-desktop.yml`, and the literal `rust-<version>` in the release
workflow's SDK cache keys. Keep every
key complete when changing any of those inputs, because an exact hit is never
re-saved.
rust-cache has the same property, and its key hashes only manifests, the
lockfile and the toolchain. When a change to the cargo command set changes the
resolved dependency feature graph, bump the Rust job's `shared-key` suffix, or
the newly required dependency builds recompile on every run.

The Rust job runs `cargo test --profile ci --workspace --exclude
sidebar-composition --exclude key-management` once; `koushi-core-testkit` and
`koushi-desktop` are workspace members, so it covers their tests. Standalone
per-package `-p` test steps for members this run already covers add no test:
each resolves its own dependency graph and feature set and only recompiles the
vendored SDK and Koushi stack. No test
is gated on `not(feature = "test-hooks")`. Production feature sets (without
dev-dependency features) are compiled by `macOS Tauri cargo check` and the
release workflow. QA binaries, macOS, Windows, and homeserver jobs stay
separate because they provide distinct feature, platform, or runtime coverage.

## Rust test stack and debug information

The repository Cargo config defaults Cargo-launched tests to `RUST_MIN_STACK=4194304` with `force=false`. This avoids debug-profile libtest stack cliffs while allowing developers and CI to override it; it does not affect packaged desktop processes launched outside Cargo.

Full debug symbols are not needed for ordinary Rust tests, headless QA, or local
iteration. The root manifest therefore pins the dev profile to line tables, so a
backtrace still names the file and line without retaining full DWARF for every
workspace crate:

```toml
[profile.dev]
debug = "line-tables-only"
```

Dependencies stay at `debug = false` in `[profile.dev.package."*"]`, and
`[profile.ci]` keeps `debug = 0` for hosted runs, so only local builds change.
Every local entry point (`cargo build`, `cargo test`, `tauri dev`, and the QA
binaries in `target/debug`) inherits it. Export `CARGO_PROFILE_DEV_DEBUG=1` for a
full-symbol LLDB/GDB session; ordinary work never needs it. Distribution builds
strip debug information.

Release proc-macros and build scripts stay unstripped. Cargo's default
`strip = "debuginfo"` on `[profile.release.build-override]` leaves
`LC_SYMTAB.stroff` misaligned, and macOS 27 dyld refuses to load those dylibs.
`tauri build` then fails with missing crates such as `serde_derive`. The
workspace sets `strip = "none"` for that override only. Shipped release
binaries still follow the release profile. Upstream rustc 1.99 aligns the
string pool (rust-lang/rust#157750); keep this override until the pinned
toolchain includes that compiler.

A large `target/` directory is disposable: after changing toolchains, profiles,
or large feature matrices, remove the stale root target rather than preserving
incompatible incremental artifacts:

```bash
kache clean -n            # preview; pair with --stale 14d to keep recent trees
kache clean -y            # remove the target/ directories under this tree
```

`rm -rf -- target` is equivalent when kache is not in use; with kache the store
can refill the removed directories without recompiling.

Do not use that cleanup for source files, `Cargo.lock`, `node_modules`, QA
artifacts, or uncommitted work. Rebuild the needed target after cleanup.

## Local GPUI builds

For a local test install, check the SDK gitlink as above, then run from the
repository root in a subshell so rustup selects the native toolchain.

```bash
(
  cd spikes/gpui-client &&
  KACHE_EXPLAIN_MISS=1 cargo build --locked --profile trial -p koushi-gpui-client --features official
)
```

Use the repository's `target/trial/koushi-gpui-client` (with `.exe` on Windows)
as the client input to the platform bundler. Keep the usual updater key,
signing and helper steps. The helper binaries use the root workspace's
`target/release`. The trial profile inherits release checks and disables LTO.
Use the release profile for distribution and release-performance measurements.
Keep the standard test and lint commands for their respective gates.

## kache miss diagnostics

When investigating a Rust build cache miss, set `KACHE_EXPLAIN_MISS=1` on the
build invocation. It records dependency-artifact and native-link input digests
that `kache why-miss` needs to name the originating dependency; without it the
report says `dependency_recording_missing: true`.

```bash
KACHE_EXPLAIN_MISS=1 cargo build
KACHE_EXPLAIN_MISS=1 cargo test -p koushi-state --test navigation_state
kache why-miss koushi-core
```

The setting is scoped to that invocation. Do not change global Cargo or kache
configuration, build profiles, or cache contents to diagnose a miss. Routine
builds do not need the variable; enable it when the source, compiler, and
argument digests are unchanged but a miss still occurs, or when a `why-miss`
report asks for dependency recording. The local headless QA runner forwards it
to the Cargo build it starts, so `KACHE_EXPLAIN_MISS=1 node
scripts/desktop-headless-local-qa.mjs --run ...` records the digests too.

## Reusing a debug build

Build the debug app once, then reuse it with `--skip-build` (optionally
`--app-binary=PATH`) so each scenario trial skips the full Tauri rebuild:

```bash
npm --prefix apps/desktop run tauri build -- --debug --no-bundle
```

`--skip-build` reuses an existing debug binary, but the QA window-title tokens
(`koushi-desktop qa session=...`) are baked into the frontend at build time
behind `VITE_KOUSHI_QA_TITLE=1`. A binary built without that env shows the
normal product title (e.g. `Koushi · 1 unread`) instead, so the lane's
`waitForLocalLoginReady` times out with "local GUI login did not reach a ready
state. Last title: Koushi · 1 unread". The runner's own build sets this env;
when pre-building manually, also set `VITE_KOUSHI_QA_TITLE=1`, or run one lane
without `--skip-build` first to produce a QA-title binary the remaining
`--skip-build` lanes can reuse.

When the Tauri CLI itself cannot run because its file watcher exhausts
`fs.inotify.max_user_watches` on a busy machine, build the same binary without
the CLI and point the lane at it:

```bash
VITE_KOUSHI_QA_TITLE=1 npm --prefix apps/desktop run build
cargo build --manifest-path apps/desktop/src-tauri/Cargo.toml --profile dev \
  --features tauri/custom-protocol
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-login --server=tuwunel \
  --skip-build --app-binary=target/debug/koushi-desktop
```

`tauri/custom-protocol` makes `tauri-build` report `dev = false`, so the binary
serves the bundled `dist` instead of `devUrl`. Without it, a plain
`cargo build --profile dev` loads `http://127.0.0.1:5173` and the lane times out
waiting for the auth screen, which looks like a product failure but is not.

After changing frontend render code, run one lane without `--skip-build` before
returning to the fast loop. A stale binary can miss new DOM contracts and fail
in ways that look like product bugs.

## Linux GUI host packages

One-time package install needs `sudo`/root, but tests and smoke then run as a
normal user; no `su` or root shell is needed for the fast loop. On Ubuntu 24.04:

```bash
sudo apt-get update && sudo apt-get install -y --no-install-recommends build-essential ca-certificates curl dbus-x11 file fontconfig fonts-dejavu-core fonts-noto-color-emoji fonts-noto-core git libayatana-appindicator3-dev libnss-wrapper libssl-dev libwebkit2gtk-4.1-dev libxdo-dev librsvg2-dev pkg-config webkit2gtk-driver x11-utils xdg-utils xvfb
cargo install tauri-driver --locked
```

Fast checks after install:

```bash
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
node scripts/desktop-linux-gui-qa.mjs --check-tools
node scripts/desktop-linux-gui-qa.mjs --list
```

For a direct release-binary launch check under WSLg, use the
[Linux/WSL release and GUI procedure](../development.md#build-on-linux--wsl-ubuntu-2404).

Reuse the existing Cargo, npm, and GUI target caches during the inner loop.

## Linux GUI QA container

Docker is the reproducible release/CI recipe, not the default fast iteration
path. Run it when you need the committed lane or want to prove the recipe end to
end.

- Build the committed lane image with `docker build -f
  docker/linux-gui.Dockerfile -t koushi-desktop-linux-gui:basic-ops .`
- The committed image includes `tuwunel` (pinned `v2.0.0`) and `zstd`, so the
  local homeserver lanes run entirely inside the container.
- The Docker recipe pins Rust toolchain `1.96.0` for reproducibility.
- The lane image includes `libnss-wrapper` so the numeric container UID can be
  given a temporary passwd/group entry during DBus-authenticated GUI smoke.

Run the lane from the repo root with the workspace mounted at `/work`:

```bash
docker run --rm -it --shm-size=2g -u "$(id -u):$(id -g)" -v "$PWD:/work" -v /tmp/koushi-desktop-cargo-home:/tmp/cargo-home -v /tmp/koushi-desktop-gui-target:/tmp/koushi-desktop-gui-target -v /tmp/koushi-desktop-npm-cache:/tmp/npm-cache -w /work -e HOME=/tmp -e RUSTUP_HOME=/opt/rustup -e CARGO_HOME=/tmp/cargo-home -e CARGO_TARGET_DIR=/tmp/koushi-desktop-gui-target -e NPM_CONFIG_CACHE=/tmp/npm-cache -e PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin koushi-desktop-linux-gui:basic-ops bash -c 'export RUSTC="$(rustup which rustc)"; export RUSTDOC="$(rustup which rustdoc)"; npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-send --server=tuwunel --artifact-dir=/work/artifacts/linux-gui-local-send-docker --timeout-ms=180000'
```

The runner writes artifacts to `artifacts/linux-gui-local-send-docker/` inside
the mounted repo. Keep that directory ignored and inspect the run log and
screenshots there when a lane fails. Keep artifact directories
scenario-specific so retries do not blur results between lanes.

## CodeGraph

When a worktree has `.codegraph/`, use CodeGraph before `rg`, `grep`, `find`,
or file reads for orientation: `codegraph explore` for architecture or flow
questions, `codegraph node` for exact symbol/file source. A new worktree without
it is initialized with `codegraph init .` before broad investigation.

## Signed macOS DMG

Signed, notarized macOS artifacts have two supported paths: the protected
`release-macos` GitHub Environment used by `.github/workflows/release-desktop.yml`,
and an attended local `zsh` session on a Mac with the project's Developer ID
Application certificate and private key installed. Never commit, paste into
logs, or store in a repository file any certificate, private key, export
password, Apple credential, or notarization token.

The CI Environment holds `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`,
`KEYCHAIN_PASSWORD`, `APPLE_API_ISSUER`, `APPLE_API_KEY`, and
`APPLE_API_PRIVATE_KEY`; `APPLE_SIGNING_IDENTITY` is an Environment variable.
Only the macOS jobs receive that Environment. They create an ephemeral keychain
and API-key file, run Tauri signing/notarization, require `codesign`, `stapler`,
and Gatekeeper verification, and delete temporary key material in an `always()`
step. The Environment deployment policy permits `main` only.

For a local build, list the available signing identities, then enter the
matching identity and Apple-ID notarization credentials into session-only
environment variables. `APPLE_PASSWORD` is an app-specific password, not the
normal Apple Account password:

```zsh
security find-identity -v -p codesigning
read -r "APPLE_SIGNING_IDENTITY?Developer ID Application identity: "
read -r "APPLE_ID?Apple ID: "
read -r "APPLE_TEAM_ID?Apple Team ID: "
read -rs "APPLE_PASSWORD?App-specific password: "; echo
export APPLE_SIGNING_IDENTITY APPLE_ID APPLE_TEAM_ID APPLE_PASSWORD
```

Run the signed repository DMG entry point. It invokes the macOS signing
credential preflight itself and stops before packaging if that gate fails. With
the variables present, Tauri signs the app and installer, submits them for
Apple notarization, and staples the notarization result during the build:

```zsh
npm --prefix apps/desktop run build:dmg:signed
```

Do not treat a zero build exit as sufficient release evidence. Resolve the
generated artifacts and require `codesign`, `stapler`, and Gatekeeper to accept
both the application and DMG before opening the installer. Remove only the two
generated bundle output directories before building, then validate exactly one
newly generated application and DMG. Run the whole sequence in a function so
every failed command returns before `open`:

```zsh
build_and_verify_signed_dmg() {
  local bundle_root app dmg
  local -a apps dmgs
  bundle_root="target/release/bundle"

  rm -rf -- "$bundle_root/macos" "$bundle_root/dmg" || return
  npm --prefix apps/desktop run build:dmg:signed || return
  apps=("${(@f)$(find "$bundle_root/macos" -maxdepth 1 -name '*.app' -print)}")
  dmgs=("${(@f)$(find "$bundle_root/dmg" -maxdepth 1 -name '*.dmg' -print)}")
  (( ${#apps[@]} == 1 && ${#dmgs[@]} == 1 )) &&
    [[ -n "$apps[1]" && -n "$dmgs[1]" ]] || {
    print -u2 "Expected exactly one current app and DMG artifact"
    return 1
  }
  app="$apps[1]"
  dmg="$dmgs[1]"

  codesign --verify --deep --strict --verbose=2 "$app" &&
    xcrun stapler validate "$app" &&
    spctl --assess --type execute --verbose=4 "$app" &&
    codesign --verify --verbose=2 "$dmg" &&
    xcrun stapler validate "$dmg" &&
    spctl --assess --type open --context context:primary-signature --verbose=4 "$dmg" &&
    open "$dmg"
}
build_and_verify_signed_dmg
```

After verification, remove the credentials from the current shell:

```zsh
unset APPLE_SIGNING_IDENTITY APPLE_ID APPLE_TEAM_ID APPLE_PASSWORD
```

## Automated desktop releases

The canonical preparation, monitoring, publication, and failure-recovery
procedure is [`docs/releases/desktop-release.md`](../releases/desktop-release.md).
Use the repository's `koushi-release` skill to execute that runbook. This file
owns only the signing-environment setup above; do not duplicate the release
procedure here.
