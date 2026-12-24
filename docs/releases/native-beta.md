**This is v0.43.0-beta.3 of the new Koushi for Mac**, for Macs with Apple
silicon and macOS 12 or later. Its window is drawn natively instead of in a web
view.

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

## In v0.43.0-beta.3

- The title bar search and actions stay inside the window and remain usable at
  narrow widths (#2704, #2707).
- The search index writes room history in batches with durable checkpoints
  (#2688, #2696).
- The notification-only update state shows manual update instructions and a
  button to open the release page (#2664, #2702).
- Added per-room timeline payload counters and memory baseline measurements
  (#2708).

## Known issues

- History loaded by scrolling back stays in memory until the room is changed (known, planned for the next beta).

Tell us what you miss, compared with the stable release, in the
[issues](https://github.com/shinaoka/koushi-matrix/issues).
