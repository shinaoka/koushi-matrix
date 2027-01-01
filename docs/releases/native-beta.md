**This is a beta of the new Koushi**, for macOS 12 or later on Apple silicon,
Linux x64 (Ubuntu 22.04 baseline) and Windows x64. Its window is drawn
natively instead of in a web view.

- It takes the place of the Koushi you have. Your accounts, messages and
  settings stay as they are, and you do not sign in again.
- Quit the older Koushi first. The two never run at once.
- On macOS and Windows, installed copies that include pre-releases are updated
  to it by themselves. On Windows, a Tauri client that includes pre-releases
  moves to the native client through `latest-beta.json`; once a Windows entry is
  in the feed, later Windows updates are installed by the client through the
  NSIS installer after an orderly shutdown. Koushi checks the installer's
  update signature before it runs it. The installer has no Windows code
  signature, so Windows may show a warning (More info, then Run anyway) at the
  first installation.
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
- On Windows, it does not start while the older Koushi runs, also in another
  Windows session of yours, but it cannot stop an older Koushi that you start
  later in another session. Do not use the two that way.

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

Known limits: the Windows in-app update, relaunch with the kept profile and
settings, and wrong-signature refusal are covered on a real `windows-2025`
runner with a throwaway updater key; production-key signing is still exercised
only by the release rehearsal. A student has used the native client on a real
Windows computer without problems. The Windows updater signature must name the announced
version; a version-less signature is refused on Windows. Koushi checks the
installer's update signature before it runs it. The installer has no Windows
code signature, so Windows may show a warning (More info, then Run anyway) at
the first installation. The key-backup changes in this release
([#2860](https://github.com/shinaoka/koushi-matrix/pull/2860): recreating a
server key backup deleted from outside Koushi when creating a recovery key;
[#2868](https://github.com/shinaoka/koushi-matrix/pull/2868): refusing a stale
local key when another device has made a new server backup) have not yet been
checked in a real window on the Mac; they will be checked after this release.
Newly received messages can take up to about 15 minutes, and up to a day in
low-priority rooms, before search finds them; a room that already shows
"Complete" in Search history can keep showing it while newer messages wait
([#2844](https://github.com/shinaoka/koushi-matrix/issues/2844)).

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).

## What's Changed

- Editing your own image, video, audio or file message that has no caption now opens the edit box with an empty caption, so you can add one ([#2856](https://github.com/shinaoka/koushi-matrix/pull/2856)).
- Koushi uses less CPU and memory in the background: typing, other people's receipt and account-data updates no longer reload an unloaded room, dropped room trackers release their updates, the MCP event feed reads only changed rooms, pending key-backup and secret-request lookups use an index instead of scanning the crypto store, and macOS notification dismissal is checked by one shared watcher across accounts ([#2827](https://github.com/shinaoka/koushi-matrix/pull/2827), [#2846](https://github.com/shinaoka/koushi-matrix/pull/2846), [#2864](https://github.com/shinaoka/koushi-matrix/pull/2864), [#2826](https://github.com/shinaoka/koushi-matrix/pull/2826), [#2858](https://github.com/shinaoka/koushi-matrix/pull/2858)).
- Updated the Linux desktop integration libraries zbus and zgvariant in the native client to fix RUSTSEC-2026-0751 and RUSTSEC-2026-0752 ([#2885](https://github.com/shinaoka/koushi-matrix/pull/2885)).
- When a history crawl finishes while live messages still wait to be indexed, Search history now shows that it is waiting instead of "Complete" ([#2861](https://github.com/shinaoka/koushi-matrix/pull/2861)).
- Creating a recovery key now recreates a server key backup that was deleted from outside Koushi ([#2860](https://github.com/shinaoka/koushi-matrix/pull/2860)), and Koushi refuses to continue with a stale local key when another device has made a new server backup ([#2868](https://github.com/shinaoka/koushi-matrix/pull/2868)). These key-backup changes have not yet been checked in a real window on the Mac. The pending key-backup and secret-request lookup change ([#2826](https://github.com/shinaoka/koushi-matrix/pull/2826)) has not been checked in the running app.
- In messages that also contain marked Matrix formulas, unmarked single-dollar TeX that starts with a braced command, such as `$\frac{1}{2}$`, is now drawn as a formula too; other `$...$` text stays as it is. Marked formulas that contain non-breaking spaces now render as well ([#2875](https://github.com/shinaoka/koushi-matrix/pull/2875)).
- Attachment captions now come from the live composer draft, so a caption typed before choosing a file is kept when a single file is attached with nothing staged yet ([#2883](https://github.com/shinaoka/koushi-matrix/pull/2883)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.8...v0.43.0-beta.9
