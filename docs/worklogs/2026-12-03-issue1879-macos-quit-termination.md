# #1879 macOS quit request (step p40.1)

Refs #1879 (tracker; stays open).

## Finding

The Element quit request was `osascript -e 'tell application "Element" to quit'`.
That is an Apple Event from Koushi to Element. Koushi is signed with
`hardenedRuntime: true` and `apps/desktop/src-tauri/entitlements.plist` is empty,
with no `NSAppleEventsUsageDescription`, so a signed build is refused by TCC
(-1743) and the quit reads as `QuitFailed` before Element is asked.

## Change

`MacElement::request_quit_for` (`migration/element_desktop.rs`) uses
`NSRunningApplication::runningApplicationsWithBundleIdentifier("im.riot.app")`
and `terminate()`. This needs no entitlement and no Info.plist key, so
`entitlements.plist` and the signing surface are untouched. The only manifest
change is two objc2 *features* (`NSRunningApplication`, `NSArray`) on crates
already depended on; `Cargo.lock` is unchanged. Nothing running is "asked, ok";
the bounded `pgrep` wait decides.

## Not determined

Not observed against a real Element: whether Electron exits on `terminate()` with
a DevTools page open, and whether the process started by direct exec of the
bundle binary is registered with LaunchServices early enough. Core's own
shutdown (`ExitRequested` barrier, `CORE_EXIT_TIMEOUT`) and SQLite `-wal`/`-shm`
handling were not changed.
