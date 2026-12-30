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
A student has used the native client on a real Windows computer without
problems. The Windows updater signature must name the announced
version; a version-less signature is refused on Windows. Koushi checks the
installer's update signature before it runs it. The installer has no Windows
code signature, so Windows may show a warning (More info, then Run anyway) at
the first installation. If the server's key backup was deleted from outside
Koushi, creating a new recovery key returns to the Secure Backup gate and the
room list stays closed; signing in and reading work normally otherwise
([#2843](https://github.com/shinaoka/koushi-matrix/issues/2843)). Newly
received messages can take a few minutes, and up to a day in low-priority
rooms, before search finds them; Search history can show "Complete" while they
still wait ([#2844](https://github.com/shinaoka/koushi-matrix/issues/2844)).

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).

## What's Changed

- The remaining native client screens, dialogs and notices now show their translated texts in all five languages, including Secure Backup and device-verification gates, sessions and encryption settings, contact security, Room Info, room creation and Spaces, the message source dialog, timeline, media viewer, search, directory, scheduled-send, account tab, sign-out and removal, settings, composer, emoji picker and diagnostics ([#2803](https://github.com/shinaoka/koushi-matrix/pull/2803), [#2809](https://github.com/shinaoka/koushi-matrix/pull/2809), [#2812](https://github.com/shinaoka/koushi-matrix/pull/2812), [#2814](https://github.com/shinaoka/koushi-matrix/pull/2814), [#2815](https://github.com/shinaoka/koushi-matrix/pull/2815), [#2816](https://github.com/shinaoka/koushi-matrix/pull/2816), [#2818](https://github.com/shinaoka/koushi-matrix/pull/2818), [#2819](https://github.com/shinaoka/koushi-matrix/pull/2819), [#2820](https://github.com/shinaoka/koushi-matrix/pull/2820), [#2821](https://github.com/shinaoka/koushi-matrix/pull/2821)).
- In compact density, rows keep their height when reactions or read receipts appear ([#2806](https://github.com/shinaoka/koushi-matrix/pull/2806)).
- Formatted messages draw correctly: text before a list or a quote is shown outside it; quotes with bold text, a link, a bare URL or a second line stay together; a space at the end of bold text is kept; and tables keep empty cells and separate paragraphs or lists in a cell ([#2831](https://github.com/shinaoka/koushi-matrix/pull/2831)).
- Koushi uses less CPU and memory in the background: it avoids repeated SQLite history reads and history replay work, computes unread counts from an index, and does timeline and account projection work only for what is shown ([#2797](https://github.com/shinaoka/koushi-matrix/pull/2797), [#2798](https://github.com/shinaoka/koushi-matrix/pull/2798), [#2802](https://github.com/shinaoka/koushi-matrix/pull/2802), [#2804](https://github.com/shinaoka/koushi-matrix/pull/2804), [#2810](https://github.com/shinaoka/koushi-matrix/pull/2810), [#2811](https://github.com/shinaoka/koushi-matrix/pull/2811), [#2813](https://github.com/shinaoka/koushi-matrix/pull/2813)).
- Updated the Linux desktop integration libraries zbus and zvariant in the native client to fix RUSTSEC-2026-0740 and RUSTSEC-2026-0741 ([#2841](https://github.com/shinaoka/koushi-matrix/pull/2841)).
- Pinned messages stay in step with the server: pinning and unpinning a message now writes the room's pinned list from the server's state, so a pin is not silently lost when the list changed meanwhile ([#2835](https://github.com/shinaoka/koushi-matrix/pull/2835)).
- Invite search now says whether a person is already in this room or in the Space, and whether they were joined or only invited ([#2833](https://github.com/shinaoka/koushi-matrix/pull/2833)).
- Pasting a file into the scheduled-message edit box attaches it instead of inserting text ([#2834](https://github.com/shinaoka/koushi-matrix/pull/2834)).
- A room-list update no longer rebuilds unrelated room data, so the room list stays responsive on large accounts ([#2832](https://github.com/shinaoka/koushi-matrix/pull/2832)).
- If closing a signed-out tab fails, the sign-in form is shown again instead of leaving the tab stuck in "Closing" ([#2838](https://github.com/shinaoka/koushi-matrix/pull/2838)).
- A message edit in a room that has threads now updates the right message ([#2847](https://github.com/shinaoka/koushi-matrix/pull/2847)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.7...v0.43.0-beta.8
