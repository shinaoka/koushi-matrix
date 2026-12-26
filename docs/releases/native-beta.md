**This is a beta of the new Koushi for Mac**, for Macs with Apple silicon and
macOS 12 or later. Its window is drawn natively instead of in a web view.

- It takes the place of the Koushi you have. Your accounts, messages and
  settings stay as they are, and you do not sign in again.
- Quit the older Koushi first. The two never run at once.
- Installed copies that include pre-releases are updated to it by themselves.
- To go back, install the
  [latest stable release](https://github.com/shinaoka/koushi-matrix/releases/latest)
  over it, and turn off "include pre-releases" there.
- There is no beta for Windows and Linux yet. Stay on the stable release.

The release workflow builds macOS arm64 (signed and notarized), and can also
build Linux x64 (AppImage and deb) and Windows x64 (official client and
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

- Hovering a reaction shows one person per row again, with a count for the people beyond the first ten ([#2727](https://github.com/shinaoka/koushi-matrix/pull/2727)).
- Long chats no longer keep growing in memory as you scroll back. The app now keeps a limited number of recent messages per room in memory (about 1,100 instead of more than 5,200 in the test rooms, cutting memory use by almost half), and reads older history back from the local store when you scroll up ([#2722](https://github.com/shinaoka/koushi-matrix/pull/2722)).
- Attachments and other media that are too large to download now show a clear "too large" message instead of a generic failure with a Retry button that could never succeed ([#2720](https://github.com/shinaoka/koushi-matrix/pull/2720)).
- A read error while loading older saved messages no longer clears the rest of that chat's stored history; you can try scrolling back again ([#2715](https://github.com/shinaoka/koushi-matrix/pull/2715)).
- Indexing long chat histories for search now runs much faster and uses less CPU and disk, and resumes where it left off after the app is closed or interrupted instead of starting over ([#2696](https://github.com/shinaoka/koushi-matrix/pull/2696)).

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.3...v0.43.0-beta.4
