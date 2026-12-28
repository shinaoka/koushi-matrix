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

Known limits: on Windows, only the update feed, signature check, installer
staging and arguments are covered by headless tests; installing an update from
the client and relaunching has not been run on a real Windows computer yet.
Drawing, fonts, input methods, scaling and the tray on Windows have not been
tried on a real computer. The Windows updater signature must name the announced
version; a version-less signature is refused on Windows. Koushi checks the
installer's update signature before it runs it. The installer has no Windows
code signature, so Windows may show a warning (More info, then Run anyway) at
the first installation.

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).

## What's Changed

- Windows updates are now installed in the client after an orderly shutdown through the NSIS installer. Koushi checks the installer's update signature before it runs it. The installer has no Windows code signature, so Windows may show a warning (More info, then Run anyway) at the first installation ([#2793](https://github.com/shinaoka/koushi-matrix/pull/2793)).
- The read-receipt hover card now shows all readers with their timestamps and scrolls when there are more; the read-receipts dialog on click is unchanged ([#2794](https://github.com/shinaoka/koushi-matrix/pull/2794)).
- Local message indexing can now be turned off for one room or for a Space; messages indexed before it is turned off stay searchable, and a beta.6 client writing the same profile drops this setting ([#2785](https://github.com/shinaoka/koushi-matrix/pull/2785)).
- Scrollbars now appear on the remaining lists and dialogs ([#2788](https://github.com/shinaoka/koushi-matrix/pull/2788)).
- Audio and video player controls now have names for screen readers ([#2786](https://github.com/shinaoka/koushi-matrix/pull/2786)).
- Koushi copies less room and user state on small updates, so it uses less CPU and memory ([#2789](https://github.com/shinaoka/koushi-matrix/pull/2789)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.6...v0.43.0-beta.7
