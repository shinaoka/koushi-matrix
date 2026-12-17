# Getting started

[User guide and version selection](README.md)

## Install Koushi

1. Open [Downloads](../../README.md#downloads) and choose the installer for your
   operating system. Check [Platform support](../../README.md#platform-support)
   before choosing a build; support differs by platform.
2. On macOS, open the DMG and copy Koushi to Applications, then launch it. On
   Windows, run the installer. On Linux, use the package appropriate to your
   distribution or make the AppImage executable and run it.
3. Use the checksum alongside the release asset when checking a download.

Koushi is a client for an existing Matrix account. Have your Matrix ID and the
sign-in method supplied by your account provider ready. If you do not have an
account yet, you can create one with any Matrix server; matrix.org is one
public option.

## Sign in

1. Enter your full Matrix ID in **Matrix ID**, for example `@alice:example.org`.
   Koushi reads the server from its server name and checks the login methods
   that server offers.
2. Optionally enter a **Device name** to identify this session on your account
   (leave it blank to use the platform default, such as `Koushi on macOS`).
3. Use the method offered by your server:
   - **Continue with OIDC** or **Continue with Single sign-on** opens the
     browser. Complete the provider's flow and return to Koushi.
   - For **Password** sign-in, enter your password, then select **Continue**.
4. Complete **Verify this session** and any secure backup setup shown before
   entering the workspace. See [Security and recovery](security-and-recovery.md).
5. Wait for your rooms to load. Older messages may take additional time to
   retrieve and decrypt.

If you started browser sign-in and want to stop or restart it, select **Cancel
browser sign-in**. Changing the Matrix ID, server, or device name also retires
a pending browser attempt, so a stale authorization page cannot sign you in. When a
sign-in attempt fails, Koushi names the cause it can confirm — incorrect Matrix
ID or password, too many attempts, an unreachable server, a timeout, or a local
encryption store problem — instead of a generic error.

The server summary under **Matrix ID** names the server Koushi is using. To sign
in with only your local username instead of a full Matrix ID, select **Change
server**, enter the server address in **Homeserver**, and type the username
(`alice` for the example above). **Check login methods** appears when Koushi
reports that the automatic check failed; select it to retry.

If **Create account** appears, it opens the account provider's registration
page. Availability depends on the server. If the server is unsupported or cannot
be reached, use [sign-in troubleshooting](troubleshooting.md#cannot-sign-in).

## Use more than one account

Select **+** (**Add account**) in the top account tab strip and use the same
sign-in flow. Existing accounts remain available while the new account signs in
or waits for verification. Pressing **+** again focuses the unfinished sign-in
tab instead of creating another one. To give up, select the close button on
that tab (**Cancel adding account**); Koushi returns to your previous account.
Complete browser sign-in for one account at a time: when another account also
waits on **Single sign-on**, finish or cancel it before retrying from the tab
you want.

Select a tab to view that account. Switching tabs does not sign out the other
accounts: they continue syncing and can receive notifications. Koushi restores
saved accounts and the selected tab on startup.

Right-click an account tab (or focus it and press Shift+F10 or the context-menu
key) to act on that account without switching to it first:

- A signed-in account offers **Account settings…**, **Sign out…**, and **Sign
  out and remove tab…**.
- A signed-out account offers **Sign in again** and **Remove tab**.

Every sign-out names the account it affects. The confirmation shows the account's
user ID and homeserver, and says when your other accounts stay signed in. The
**Sign out of** *account* button in **Account Settings → Sessions** and the menu
bar's **Sign Out of** *account* both act on the selected account only. Signing
out keeps the tab as signed out; **Sign out and remove tab** also removes it.

## Open a conversation

Select **Home** at the top of the left rail. Select a room or direct message
from the sidebar, or open **Invites** to review an invitation. To start a
conversation or join a room by address, see [Rooms and Spaces](rooms-and-spaces.md).

The center pane shows the conversation. Context such as room information,
search results, or a thread can appear on the right.

## Find settings

Select the account icon at the bottom of the left rail to open **Account
Settings**, or the gear at the top right to open device-wide **App Settings**.
Both open a dialog with categories on the left and settings on the right. See
[Settings and help](settings.md) for the location of every setting. Settings
for a particular room are available through **Room info** in that room's header.

For keyboard behavior, open **App Settings → Keyboard**. This shows the
shortcuts for your platform and lets you choose how Enter sends a message.
