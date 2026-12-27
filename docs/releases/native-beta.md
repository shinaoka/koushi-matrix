**This is a beta of the new Koushi**, for macOS 12 or later on Apple silicon
and, when included in this release, Linux x64 (Ubuntu 22.04 baseline) and
Windows x64. Its window is drawn natively instead of in a web view.

- It takes the place of the Koushi you have. Your accounts, messages and
  settings stay as they are, and you do not sign in again.
- Quit the older Koushi first. The two never run at once.
- On macOS, installed copies that include pre-releases are updated to it by
  themselves. On Windows, a Tauri client that includes pre-releases moves to the
  native client through `latest-beta.json`; later native updates are offered as
  notifications only. On Linux, the AppImage, deb, RPM and pacman packages are
  installed and updated by hand; there are no in-app updates. All non-macOS
  updates are installed by hand.
- To go back, install the
  [latest stable release](https://github.com/shinaoka/koushi-matrix/releases/latest)
  over it, and turn off "include pre-releases" there. On Linux, install the
  older package with its dependencies: `sudo apt install --allow-downgrades
  ./<older>.deb` or `sudo dnf downgrade ./<older>.rpm`. The 0.42.6 release
  ships only the pacman archive, `PKGBUILD` and `SRCINFO`, not a built
  package; build the older package with `makepkg` from that release, then
  install it with `sudo pacman -U <older.pkg.tar.zst>`. The AppImage is a
  single file, so replace it with the older one.
- Stay on the stable release for any system that is not included in this
  release.
- When Windows is included: it does not start while the older Koushi runs, also
  in another Windows session of yours, but it cannot stop an older Koushi that
  you start later in another session. Do not use the two that way.

The release workflow builds the systems chosen for a run: macOS arm64 (signed
and notarized, on by default), and Linux x64 (AppImage, deb, RPM and pacman) and
Windows x64 (official client, assistant programs and installer) when enabled.
It publishes only when every system selected for it succeeded.
`latest-beta.json` has one entry per system at the same version, with the
Windows entry added last (gated separately by `windows_feed`); once it is
present, every Windows installation that includes pre-releases moves to the
native client by itself. Every release, including this beta, is published only
after the maintainer's explicit approval.

Playing audio and video inside the window needs macOS 14 or later. On an older
system they open in another app.

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).

## What's Changed

- Ordinary crawler membership checks no longer open the full search index reader, reducing idle CPU while Koushi runs in the background ([#2773](https://github.com/shinaoka/koushi-matrix/pull/2773)).
- State copies and delta work for small action batches are now bounded, lowering idle CPU and allocation churn ([#2772](https://github.com/shinaoka/koushi-matrix/pull/2772)).
- On Windows, signing in through the browser now returns to the running client, and the installer registers Koushi's browser link handlers, Start Menu shortcuts and uninstall entry ([#2761](https://github.com/shinaoka/koushi-matrix/pull/2761)).
- The native release workflow can now build and publish each system separately and merges same-version entries in `latest-beta.json`, including the Windows installer and feed entry ([#2768](https://github.com/shinaoka/koushi-matrix/pull/2768)).
- Updated zbus to 6.9.0 and ignored the older 5.x advisory ([#2775](https://github.com/shinaoka/koushi-matrix/pull/2775)).
- On Windows the native client and the older Tauri client no longer run at the same time: whichever starts second shows the running one and leaves, and the browser's sign-in answer is handed to the running client only through a verified same-user pipe ([#2760](https://github.com/shinaoka/koushi-matrix/pull/2760)).
- Linux desktop notifications now work in the native client, including notification actions, sounds, withdrawal and taskbar badges through the freedesktop session bus ([#2762](https://github.com/shinaoka/koushi-matrix/pull/2762)).
- Added a test that the native image viewer shows nothing until the original image arrives after a warm thumbnail ([#2767](https://github.com/shinaoka/koushi-matrix/pull/2767)).
- Added an RPM package for Linux x64 and documented Ubuntu 22.04 as the baseline, including package checks and rollback steps ([#2765](https://github.com/shinaoka/koushi-matrix/pull/2765)).
- Fixed cleanup and the no-session-bus refusal check in the Linux native/Tauri interoperability test ([#2769](https://github.com/shinaoka/koushi-matrix/pull/2769)).
- Added a Linux test that checks exclusion and data takeover between the native client and the released Tauri client ([#2766](https://github.com/shinaoka/koushi-matrix/pull/2766)).
- The Windows native client now carries its release subsystem, executable icon and version, and a startup dialog ([#2763](https://github.com/shinaoka/koushi-matrix/pull/2763)).
- Windows notifications and taskbar badges now work in the native client ([#2764](https://github.com/shinaoka/koushi-matrix/pull/2764)).
- Added a test that the native viewer consumes the original image after a warm thumbnail ([#2757](https://github.com/shinaoka/koushi-matrix/pull/2757)).
- Timeline notice lines are now translated and shown as full sentences in every supported language ([#2758](https://github.com/shinaoka/koushi-matrix/pull/2758)).
- Search and filter boxes in the native client now fold CJK character width so matching behaves as expected for Japanese, Chinese and Korean text ([#2756](https://github.com/shinaoka/koushi-matrix/pull/2756)).
- Raised and logged desktop renderer performance budgets on shared CI runners ([#2752](https://github.com/shinaoka/koushi-matrix/pull/2752)).
- The Linux AppImage smoke test now stops its process group before cleanup ([#2750](https://github.com/shinaoka/koushi-matrix/pull/2750)).
- Headless QA runtimes now use a short live-search batching delay so search scenarios do not time out; product behaviour is unchanged ([#2747](https://github.com/shinaoka/koushi-matrix/pull/2747)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.5...v0.43.0-beta.6
