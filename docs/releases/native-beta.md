**This is a beta of the new Koushi**, for macOS 12 or later on Apple silicon
and, when included in this release, Linux x64 (Ubuntu 22.04 baseline) and
Windows x64. Its window is drawn natively instead of in a web view.

- It takes the place of the Koushi you have. Your accounts, messages and
  settings stay as they are, and you do not sign in again.
- Quit the older Koushi first. The two never run at once.
- On macOS and Windows, installed copies that include pre-releases are updated
  to it by themselves. On Windows, a Tauri client that includes pre-releases
  moves to the native client through `latest-beta.json`; once a Windows entry is
  in the feed, later Windows updates are installed by the client from the same
  signed feed (the installer stays unsigned, the updater signature is checked).
  On Linux, the AppImage, deb, RPM and pacman packages are installed and updated
  by hand; the client can show a notice with a link to the release page, but
  installs nothing itself. All Linux updates are installed by hand.
- To go back, install the
  [latest stable release](https://github.com/shinaoka/koushi-matrix/releases/latest)
  over it, and turn off "include pre-releases" there. On macOS, install it over
  the beta. On Windows, the stable installer refuses to replace a newer version
  silently or passively: uninstall the beta first (its uninstaller keeps your
  data folder and saved credentials), then run the stable installer; or run the
  stable installer interactively and choose "Uninstall before installing". On
  Linux, install the older package with its dependencies:
  `sudo apt install --allow-downgrades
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

- Koushi uses less CPU when idle ([#2773](https://github.com/shinaoka/koushi-matrix/pull/2773), [#2772](https://github.com/shinaoka/koushi-matrix/pull/2772), [#2775](https://github.com/shinaoka/koushi-matrix/pull/2775)).
- Linux desktop notifications now work in the native client: click a notification to open its conversation, sounds play without going through the session bus, cleared notifications are withdrawn, and compatible launchers show unread counts as taskbar badges ([#2762](https://github.com/shinaoka/koushi-matrix/pull/2762)).
- An RPM package is now available for Linux x64, with Ubuntu 22.04 as the baseline; rollback steps are documented ([#2765](https://github.com/shinaoka/koushi-matrix/pull/2765)).
- Timeline notice lines are now translated and shown as full sentences in every supported language ([#2758](https://github.com/shinaoka/koushi-matrix/pull/2758)).
- Search and filter boxes in the native client now fold CJK character width so matching behaves as expected for Japanese, Chinese and Korean text ([#2756](https://github.com/shinaoka/koushi-matrix/pull/2756)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.5...v0.43.0-beta.6
