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

Playing audio and video inside the window needs macOS 14 or later. On an older
system they open in another app.

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).

## What's Changed

- The native app no longer makes periodic checks to keep its default data folder reserved while idle ([#2700](https://github.com/shinaoka/koushi-matrix/pull/2700)).
- Small timeline updates copy only the message rows they change, not the whole timeline ([#2703](https://github.com/shinaoka/koushi-matrix/pull/2703)).
- Automatically filling gaps in the timeline no longer loads older stored messages that are off screen ([#2706](https://github.com/shinaoka/koushi-matrix/pull/2706)).

History loaded by scrolling back stays in memory until you switch rooms; this is planned to change in the next beta.

**Full Changelog**: https://github.com/shinaoka/koushi-matrix/compare/v0.43.0-beta.2...v0.43.0-beta.3
