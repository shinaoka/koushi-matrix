# Linux assetProtocol and AppImage media framework

Status: current policy and recorded decision status (reconstructed from
repository history and merged PRs as of 2026-12-13). Points not established by
an explicit decision or recorded runtime measurement are marked **Unconfirmed**.

## Linux `assetProtocol` handling and scope

### Decision: retain the narrow scope; do not use `asset://` for playback

The chosen playback path is IPC bytes → `blob:`, not Linux `asset://`
([PR #2322](https://github.com/shinaoka/koushi-matrix/pull/2322), locked by
[PR #2351](https://github.com/shinaoka/koushi-matrix/pull/2351)). Keep the
existing account-media allow-list for the asset protocol handler; it is not
an allow-list for `libgsttauriasset.so`.

The custom-scheme playback path was replaced because WebKitGTK refuses it.
Switching to Tauri's GStreamer `asset://` path is not an approved substitute:
it bypasses that allow-list, and
[#2327](https://github.com/shinaoka/koushi-matrix/issues/2327) requires an
explicit security policy decision before relying on it. Contributors must not
treat the Tauri upgrade or the issue's closure as that approval, nor broaden
the filesystem scope to fix playback. Disabling the asset protocol entirely
remains a separate, unaudited question below.

### Current configuration and scope

- **Tauri feature and config:** `apps/desktop/src-tauri/Cargo.toml` enables the
  Tauri `protocol-asset` feature (`tauri = "2.13"`), and
  `apps/desktop/src-tauri/tauri.conf.json` sets
  `app.security.assetProtocol.enable: true` with the static scope:
  `["$LOCALDATA/koushi-desktop/accounts/v2/*/media-downloads/**"]`.
- **Runtime scope registration:** `allow_account_media_cache_dirs` in
  `apps/desktop/src-tauri/src/lib.rs` grants
  `app.asset_protocol_scope().allow_directory(cache_dir, true)` for each active
  account's managed media cache directory.
- **Preflight enforcement:** `scripts/desktop-release-preflight.mjs` requires
  `assetProtocol.enable === true`, rejects broad `$APPDATA/**`, `$APPDATA/*`,
  `$APPLOCALDATA/**`, and `$APPLOCALDATA/*` scopes, and requires the
  `$LOCALDATA/koushi-desktop/accounts/v2/*/media-downloads/**` scope entry.
- **CSP boundary (`csp` and `devCsp` in `tauri.conf.json`):**
  - `img-src` allows `asset:`, `http://asset.localhost`, and
    `https://asset.localhost` alongside the custom `koushi-thumbnail:` and
    `koushi-media:` schemes.
  - `media-src` allows only `koushi-media:`, `http://koushi-media.localhost`,
    `https://koushi-media.localhost`, and `blob:`. **`asset:` and
    `asset.localhost` are not allowed in `media-src`.**

### Inline audio/video playback does not rely on `asset://`

Linux WebKitGTK (`webkit2gtk-4.1`) refuses custom URI schemes such as
`koushi-media://` inside `<audio>` and `<video>` elements (upstream WebKit bug
146351, `tauri-apps/tauri#8654`; reported in
[#2315](https://github.com/shinaoka/koushi-matrix/issues/2315)).

Instead of migrating inline media to `asset://`, Koushi adopted a single
cross-platform IPC-bytes to `blob:` URL path in
[PR #2322](https://github.com/shinaoka/koushi-matrix/pull/2322) (2026-12-08):

- `read_downloaded_media_bytes` reuses `resolve_managed_file` (keeping local
  filesystem paths adapter-private) with a 64 MiB cap
  (`MAX_INLINE_PLAYER_BYTES`).
- `InlineMediaPlayer` builds a `blob:` URL from those bytes and revokes it on
  unmount, source change, and unsupported-format error
  ([PR #2353](https://github.com/shinaoka/koushi-matrix/pull/2353), 2026-12-09).
- Headless Playwright tests on Chromium and WebKit
  ([PR #2351](https://github.com/shinaoka/koushi-matrix/pull/2351), 2026-12-10)
  assert that inline `<audio>` and `<video>` elements use `blob:` URLs and never
  `koushi-media:` or `asset:`.

### Tauri 2.13 `libgsttauriasset.so` scope caveat

Upgrading to Tauri 2.13.0 (`tauri-bundler` 2.11.0,
[PR #2329](https://github.com/shinaoka/koushi-matrix/pull/2329), 2026-12-10)
caused Linux `deb`, `rpm`, and `pacman`
([PR #2331](https://github.com/shinaoka/koushi-matrix/pull/2331), 2026-12-10)
bundles to ship `/usr/lib/Koushi/gstreamer-1.0/libgsttauriasset.so` (from
`tauri-apps/tauri-gstreamer-plugin`). On Linux in Tauri 2.13.1, the startup
runtime gate is `cfg!(feature = "protocol-asset")` alone: when compiled with
`protocol-asset`, Tauri prepends that plugin directory to `GST_PLUGIN_PATH` (for
`deb`, `rpm`, and `pacman` bundles, or `~/.cache/tauri/gstreamer-1.0/<arch>` in
`dev` builds) and adds `asset` to `WEBKIT_GST_ALLOWED_URI_PROTOCOLS`.
`app.security.assetProtocol.enable` is not checked at runtime; instead,
`tauri-build` enforces at compile time that `Cargo.toml`'s `tauri` features
match `tauri.conf.json` (requiring `protocol-asset` when `enable: true`).

- **Scope bypass in the GStreamer plugin:** As documented upstream and recorded
  in [#2327](https://github.com/shinaoka/koushi-matrix/issues/2327),
  `libgsttauriasset.so` reads requested files directly rather than through
  Tauri's `asset://` protocol handler. Media playback through `asset://` on
  Linux is therefore **not constrained by `app.security.assetProtocol.scope`**
  — any file readable by the OS user can be read by the plugin.
- **Current posture:** Koushi does not use `asset://` for media playback and
  excludes `asset:` from `media-src`. Relying on `asset://` for downloaded media
  on Linux requires an explicit engineering security policy decision first
  ([#2327](https://github.com/shinaoka/koushi-matrix/issues/2327)).
- **Build-time fetch resolved:** In Tauri 2.13.0 (`tauri-bundler` 2.11.0),
  bundling downloaded `libgsttauriasset.so` over the network (hash-pinned),
  which broke offline builds
  ([#2327](https://github.com/shinaoka/koushi-matrix/issues/2327)). Updating to
  Tauri 2.13.1 / `tauri-bundler` 2.11.1
  ([PR #2416](https://github.com/shinaoka/koushi-matrix/pull/2416), 2026-12-13)
  embeds the plugin in the bundler (`tauri-apps/tauri#16711`).

## AppImage media framework (WebKitGTK / GStreamer) and known constraints

### Decision status: host media framework today; permanent policy unresolved

The shipped configuration leaves `bundleMediaFramework` unset (`false`) and
uses the host media framework. Inline playback uses `blob:` and therefore does
not require bundling Tauri's `asset://` plugin.

Enabling `bundleMediaFramework` was considered in
[#2327](https://github.com/shinaoka/koushi-matrix/issues/2327), with an estimated
15–35 MB size cost, but the public record contains **no explicit permanent
approval or rejection**. [PR #2351](https://github.com/shinaoka/koushi-matrix/pull/2351)
covered the `blob:` regression and expressly left the other items untouched;
closing the issue did not settle this packaging choice. Do not describe size
as a recorded reason for rejecting bundling, or reopen the settled playback
transport choice merely to obtain the plugin. A future bundling decision must
address the unmeasured codec, licensing, size, and runtime questions below.

### Current AppImage configuration

- `apps/desktop/src-tauri/tauri.conf.json` does **not** set
  `bundle.linux.appimage.bundleMediaFramework`, leaving Tauri's default
  (`false`).
- `.github/workflows/release-desktop.yml` builds `Koushi-linux-x64.AppImage` on
  `ubuntu-22.04` without installing extra GStreamer codec packages on the runner
  (see the [desktop release runbook](../releases/desktop-release.md)).
- As a result, the shipped AppImage bundles neither GStreamer nor
  `libgsttauriasset.so`; it uses the host system's `webkit2gtk-4.1` and host
  GStreamer plugins.
- Because inline audio/video uses the IPC-bytes to `blob:` path rather than
  `asset://`, the AppImage does not depend on `libgsttauriasset.so` for inline
  playback.

### Comparison with Linux distribution packages

Distribution packages declare codec plugins as recommendations or optional
dependencies rather than hard `depends`, because codec licensing and package
names vary by distribution
([#2350](https://github.com/shinaoka/koushi-matrix/issues/2350)):

- `deb`: `recommends` includes `gstreamer1.0-libav`
  ([PR #2352](https://github.com/shinaoka/koushi-matrix/pull/2352), 2026-12-09).
- `rpm`: `recommends` includes `gstreamer1-plugin-libav`
  ([PR #2352](https://github.com/shinaoka/koushi-matrix/pull/2352), 2026-12-09).
- `pacman`: `optdepends` includes `gst-plugins-good` and `gst-libav`
  ([PR #2331](https://github.com/shinaoka/koushi-matrix/pull/2331), 2026-12-10).
- `AppImage`: has no package-manager `recommends`/`optdepends` mechanism, so
  playback depends entirely on the GStreamer plugins already installed on the
  host.

### Known constraints

- **Host GStreamer codec dependency:** WebKitGTK decodes only codecs provided by
  the host's GStreamer plugins. H.264 MP4 videos commonly sent from phones fail
  when no H.264 decoder (such as `gstreamer1.0-libav`,
  `gstreamer1-plugin-libav`, or `gst-libav`) is installed. On
  `MEDIA_ERR_DECODE` or `MEDIA_ERR_SRC_NOT_SUPPORTED`, `InlineMediaPlayer`
  revokes the `blob:` URL, displays the unsupported-format notice, and keeps the
  Save action ([PR #2352](https://github.com/shinaoka/koushi-matrix/pull/2352),
  [PR #2353](https://github.com/shinaoka/koushi-matrix/pull/2353)). WebKitGTK
  caches its GStreamer plugin registry per process, so installing a decoder
  requires restarting Koushi (see
  [troubleshooting](../help/troubleshooting.md#a-video-or-audio-file-will-not-play)).
- **64 MiB inline playback cap:** `MAX_INLINE_PLAYER_BYTES` limits inline
  audio/video to 64 MiB because bytes are held in memory across IPC and in the
  `Blob`. Larger files omit the inline player and offer Save only
  ([PR #2322](https://github.com/shinaoka/koushi-matrix/pull/2322)).
- **Full-file buffering before playback starts:** Because `InlineMediaPlayer`
  reads the entire file over IPC before creating the `Blob`, playback does not
  stream progressively before download completes
  ([#2315](https://github.com/shinaoka/koushi-matrix/issues/2315)). Audio
  elements use `preload="auto"` so WebKitGTK reads duration for formats like Ogg
  that store length at the end of the file, while video keeps
  `preload="metadata"`
  ([PR #2338](https://github.com/shinaoka/koushi-matrix/pull/2338), 2026-12-10).
- **AppImage `bundleMediaFramework` size trade-off:** Upstream and
  [#2327](https://github.com/shinaoka/koushi-matrix/issues/2327) note that
  enabling `bundle.linux.appimage.bundleMediaFramework: true` bundles GStreamer
  and increases AppImage size by roughly 15–35 MB.

## Decision log and evidence

| Date | Reference | Recorded decision or fact |
| --- | --- | --- |
| 2026-06-20 | `dea189dac`, `3c4e69bc3` | Enabled Tauri `assetProtocol` for local media/avatar display. |
| 2026-06-23 | `75521b0ab`, `59e0dacd6` | Introduced the `koushi-thumbnail:` protocol and narrowed runtime asset cache directories (`75521b0ab`); hardened `koushi-thumbnail:` and narrowed static `assetProtocol.scope` to `$LOCALDATA/koushi-desktop/media_downloads/**` (`59e0dacd6`). |
| 2026-08-28 | `622555142` | Added Linux x64 AppImage, deb, and RPM release packaging without `bundleMediaFramework`. |
| 2026-10-03 | `e0e81d1df` | Narrowed static `assetProtocol.scope` to `$LOCALDATA/koushi-desktop/accounts/v2/*/media-downloads/**` and added runtime `allow_account_media_cache_dirs`. |
| 2026-12-08 | [#2315](https://github.com/shinaoka/koushi-matrix/issues/2315), [PR #2322](https://github.com/shinaoka/koushi-matrix/pull/2322) | Switched inline audio/video to IPC bytes → `blob:` URL (64 MiB cap) and added `blob:` to `media-src` instead of relying on `koushi-media://` or `asset://` on WebKitGTK. |
| 2026-12-09 | [#2350](https://github.com/shinaoka/koushi-matrix/issues/2350), [PR #2352](https://github.com/shinaoka/koushi-matrix/pull/2352), [PR #2353](https://github.com/shinaoka/koushi-matrix/pull/2353) | Added unsupported-format fallback with eager `blob:` revocation, `deb`/`rpm` `recommends` for GStreamer libav decoders, and user restart guidance. |
| 2026-12-10 | [PR #2338](https://github.com/shinaoka/koushi-matrix/pull/2338) | Set inline `<audio>` to `preload="auto"` for WebKitGTK `blob:` duration probing; kept `<video>` on `preload="metadata"`. |
| 2026-12-10 | [#2327](https://github.com/shinaoka/koushi-matrix/issues/2327), [PR #2329](https://github.com/shinaoka/koushi-matrix/pull/2329) | Upgraded to Tauri 2.13.0 (`tauri-bundler` 2.11.0); recorded `libgsttauriasset.so` scope bypass and AppImage `bundleMediaFramework` question in #2327. |
| 2026-12-10 | [PR #2331](https://github.com/shinaoka/koushi-matrix/pull/2331) | Added Linux `pacman` bundle with `gst-plugins-good` and `gst-libav` `optdepends` (ships `libgsttauriasset.so`). |
| 2026-12-10 | [PR #2351](https://github.com/shinaoka/koushi-matrix/pull/2351) | Closed #2327 with Chromium + headless WebKit Playwright tests locking inline playback to `blob:` (never `koushi-media:` or `asset:`). |
| 2026-12-13 | [PR #2416](https://github.com/shinaoka/koushi-matrix/pull/2416) | Upgraded to Tauri 2.13.1 (`tauri-bundler` 2.11.1), embedding `libgsttauriasset.so` at build time (`tauri-apps/tauri#16711`). |

## Unconfirmed and open items

- **Unconfirmed (not formally decided) — permanent AppImage `bundleMediaFramework` policy:**
  [#2327](https://github.com/shinaoka/koushi-matrix/issues/2327) listed deciding
  whether to enable `bundle.linux.appimage.bundleMediaFramework` as a to-do
  item, but closed via
  [PR #2351](https://github.com/shinaoka/koushi-matrix/pull/2351) without
  recording a standalone permanent yes/no decision. The current setting is
  simply Tauri's default (`false`, unset in `tauri.conf.json`).
- **Unconfirmed — live inline playback inside `Koushi-linux-x64.AppImage`:**
  Recorded Linux verifications tested an installed `.deb` on Ubuntu 26.04 arm64
  ([#2315](https://github.com/shinaoka/koushi-matrix/issues/2315)), MiniBrowser
  on Arch ([#2350](https://github.com/shinaoka/koushi-matrix/issues/2350)), and
  Playwright headless WebKit on `ubuntu-24.04`
  ([PR #2351](https://github.com/shinaoka/koushi-matrix/pull/2351)). No
  end-to-end playback test inside the built AppImage is recorded in this
  repository.
- **Unconfirmed — behavior of `bundleMediaFramework: true` in release CI:**
  Exact AppImage size impact, bundled codec coverage (including H.264/AAC),
  redistribution/licensing implications, and cross-distro runtime behavior when
  building on `ubuntu-22.04` have not been tested or measured in this
  repository.
- **Unconfirmed (not yet decided) — disabling `assetProtocol` on Linux or altogether:**
  `assetProtocol.enable: true` remains required by
  `scripts/desktop-release-preflight.mjs` and referenced by the `convertFileSrc`
  fallback in `apps/desktop/src/backend/tauri/linkMediaPort.ts`. Whether all
  remaining callers can be removed so `protocol-asset` / `assetProtocol` can be
  disabled has not been audited or decided.
- **Unconfirmed — runtime containment of `libgsttauriasset.so` via `media-src` CSP:**
  Because the `protocol-asset` Cargo feature remains enabled (required at compile
  time by `assetProtocol.enable: true`), Linux `deb`, `rpm`, and `pacman`
  packages still ship `libgsttauriasset.so`, prepend its directory to
  `GST_PLUGIN_PATH`, and add `asset` to `WEBKIT_GST_ALLOWED_URI_PROTOCOLS` at
  startup. Whether WebKitGTK's `media-src` CSP
  completely prevents a compromised renderer from invoking `libgsttauriasset.so`
  against arbitrary user-readable paths has not been verified by a security test
  in this repository.
- **Unconfirmed — end-to-end playback via Tauri 2.13's `libgsttauriasset.so`:**
  Koushi remained on `blob:` playback rather than migrating to `asset://`, so
  the [#2315](https://github.com/shinaoka/koushi-matrix/issues/2315) media set
  has not been tested through `libgsttauriasset.so` on an installed Tauri 2.13
  package.
