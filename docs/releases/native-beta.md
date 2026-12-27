**This is a beta of the new Koushi for Mac**, for Macs with Apple silicon and
macOS 12 or later. Its window is drawn natively instead of in a web view.

- It takes the place of the Koushi you have. Your accounts, messages and
  settings stay as they are, and you do not sign in again.
- Quit the older Koushi first. The two never run at once.
- Installed copies that include pre-releases are updated to it by themselves.
- To go back, install the
  [latest stable release](https://github.com/shinaoka/koushi-matrix/releases/latest)
  over it, and turn off "include pre-releases" there. On Linux, install the
  older package with its dependencies: `sudo apt install --allow-downgrades
  ./<older>.deb` or `sudo dnf downgrade ./<older>.rpm`. The 0.42.6 release
  ships only the pacman archive, `PKGBUILD` and `SRCINFO`, not a built
  package; build the older package with `makepkg` from that release, then
  install it with `sudo pacman -U <older.pkg.tar.zst>`. The AppImage is a
  single file, so replace it with the older one.
- There is no beta for Windows yet, and a Mac-only release carries no Linux
  beta either. Stay on the stable release.
- When there is one for Windows: it does not start while the older Koushi runs,
  also in another Windows session of yours, but it cannot stop an older Koushi
  that you start later in another session. Do not use the two that way.

The release workflow builds macOS arm64 (signed and notarized), and can also
build Linux x64 (AppImage, deb, RPM and pacman) and Windows x64 (official client and
assistant programs) when the maintainer enables those systems. It publishes a
release only when every system selected for it succeeded. A Windows entry in
`latest-beta.json` would move every Windows installation that includes
pre-releases to the native client by itself, so it goes in last; there is no
Windows entry yet. Every release, including this beta, is published only after
the maintainer's explicit approval.

Playing audio and video inside the window needs macOS 14 or later. On an older
system they open in another app.

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).

## What's Changed

- When Koushi cannot install an update by itself, the update screen now says so and offers a button that opens the release page, instead of an install button that could not work ([#2702](https://github.com/shinaoka/koushi-matrix/pull/2702)).
- New messages become searchable in batches, about 15 minutes after they arrive in ordinary chats and 24 hours after in low-priority ones, so search indexing does less work while you chat ([#2740](https://github.com/shinaoka/koushi-matrix/pull/2740)).
- A message that is deleted while its saved copy cannot be read no longer stops new messages from arriving in that chat; the deletion is remembered and applied once the message can be read ([#2741](https://github.com/shinaoka/koushi-matrix/pull/2741)).
- Scrolling back while an earlier page is still loading no longer ignores your scroll or leaves the loading state stuck; the request waits its turn and cancels cleanly ([#2734](https://github.com/shinaoka/koushi-matrix/pull/2734)).
- If search indexing of a chat is interrupted, it now picks up where it stopped instead of starting that chat over ([#2726](https://github.com/shinaoka/koushi-matrix/pull/2726)).
- Signing in through an older single sign-on server that leaves the device name blank now uses the standard device name for your system instead of the fixed name "Koushi" ([#2737](https://github.com/shinaoka/koushi-matrix/pull/2737)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.4...v0.43.0-beta.5
