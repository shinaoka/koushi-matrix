# Security and recovery

[User guide and version selection](README.md)

## Verify a session after sign-in

Account sign-in and access to encryption keys are separate steps. At
**Verify this session**, use an offered verification method:

- With a recovery key, enter it in **Recovery secret** and choose
  **Verify with recovery key**.
- With another device, first open that already verified app or session and keep
  it open. Then select **Verify with another device** and follow the
  confirmation. The request appears in the open session; it may not arrive as a
  notification. If matching emoji are displayed, compare them on both devices
  before choosing **They match**. Choose **They do not match** if they differ.
- On a brand-new account, choose **Create secure backup** (a backup
  passphrase is optional). Your new recovery key is shown on screen; record it
  as described in the next section, then choose **I saved the recovery key**.

The available choices depend on your account. Koushi recommends the recovery
key when available; another device can be offline or missing keys. Wait for
verification to finish rather than repeatedly starting new requests.

## When verification does not go through

Device-to-device verification has a time limit. If the other session does not
answer within about two minutes, Koushi stops waiting and shows an error
instead of leaving the screen hanging. Try again with an already verified app
or session open, or switch to a method that does not need one:

- Your recovery key or security phrase, when the account offers it.
- Restoring secure backup, which also brings back your encrypted history.
- Importing a room key export file under **Account Settings → Encryption**, if
  you saved one from another client.

If the screen says **This session cannot upload new encryption keys**, the
server already holds an encryption key with the same identifier as one this
session tried to publish. Other sessions may then never offer a verification
request to this one. Sign in again on this device to create a new session, and
restore secure backup afterwards to get your history back. Verifying with your
recovery key keeps working in the meantime.

Koushi itself verifies a session with the recovery key or with matching emoji
on another device; it never starts a verification from a QR code, so no QR
success here can leave the session unverified. A verification you completed in
another client may have used one.

## Unverified sessions on your account

When you sign in, and afterwards at most once every 24 hours, Koushi checks
which sessions are signed in to your account. If this session is verified and
another session is not, a popup titled **Unverified sessions on** followed by
the account name appears. It shows the account's user ID and homeserver, how
many sessions are signed in, how many are not verified, and lists the
unverified ones with their last activity.

- **Review sessions** opens **Account Settings → Sessions**, where **Other
  sessions** lists every other session of that account.
- **Later** closes the popup until the next check.

If you do not recognize a session, how you sign it out depends on your server
and account:

- When your server provides an account-management page (including OAuth/MAS
  servers), use **Manage account & devices** to sign the session out in your
  browser.
- On a native Matrix account whose server has no account-management page
  (**Manage account & devices** is absent), **Account Settings → Sessions**
  offers **Sign out** for each other session and **Sign out all unverified
  sessions**. Koushi asks for your account password to answer the server's
  confirmation (UIA) challenge, re-checks the session list after signing
  sessions out, and never offers to sign out the session you are currently
  using.
- If neither **Manage account & devices** nor the in-app **Sign out** buttons
  are offered — or if the server requires a confirmation step other than a
  password — sign the session out from another Matrix client.

If you do recognize a session, verify it from that device.

## Complete secure backup setup

If **Secure backup required** appears, follow the offered recovery or setup
flow. An existing backup may ask for its recovery key. A new backup shows its
recovery key on screen. Record it somewhere safe: use **Copy**, or optionally
**Save to file…**, then choose **I saved the recovery key** to continue. The
key is not shown again after that confirmation. If the app closes before you
confirm, the unsaved key cannot be recovered; choose **Create new recovery
key** to replace it (the previous key stops working).

If another Matrix client turned secure backup off for the account, the gate says
the backup was disabled. While the gate shows that, Secure Backup is required
before this account can be used in Koushi: the only ways on are **Re-enable
secure backup** or **Sign out**, and there is no read-only way past this gate.
Re-enabling creates the account's backup and shows its recovery key; the other
Matrix clients signed in to the account need that key before they can read
encrypted history.

If the gate says Koushi is waiting for its first sync response, no Secure
Backup request has been attempted yet. Check your connection and choose
**Retry secure backup** to restart the stalled initial sync attempt.

If the gate keeps reporting a problem after **Retry secure backup**, choose
**Open secure backup diagnostics** to read what actually failed. The dialog
opens while the gate is still in the way and says whether Koushi got no response
at all, how long it waited, or which kind of server response came back, so you
can tell a network problem from a server one.

Do not give recovery keys, backup passphrases, or exported keys to an AI
assistant or include them in an issue. These are credentials for encrypted
history, not diagnostic information.

## Show or replace your recovery key from Settings

Once your backup is active, **Settings → Encryption** has a **Recovery key**
section. The account's current key cannot be shown again from Settings; the
section says so rather than offering a key it cannot display. A key that is
still on screen from another step, such as a passphrase change, does appear here
until you choose **I saved the recovery key**.

Koushi can also keep a copy of your recovery key in this computer's secure
credential store (macOS Keychain, Windows Credential Manager, or the system
secret service on Linux). The native client offers this with **Also keep it on
this computer**, on by default, when it shows a new key and when you enter a key
at the recovery or verification screen. With a kept copy, the recovery or
verification screen offers **Use the key kept on this computer**, and signing
out asks whether to leave the copy on this computer. In the native client,
**Settings → Encryption → Recovery key** reports whether a copy is kept and
offers **Remove from this computer**; removing it does not change the recovery
key itself, so make sure you have it somewhere else. A copy kept only on this
computer is lost if the computer is lost or shared; save the key outside the
computer as well.

**Create new…** replaces a lost key after an explicit confirmation: your
previous recovery key and security phrase stop working, including in other
Matrix clients. The Secure Backup prompt then shows the new key and stays in the
way, with sending closed, until you choose **I saved the recovery key**; use
**Copy** or **Save to file…** first. Cancelling the confirmation changes
nothing. If the app closes before you confirm, the new key cannot be shown again
either; create another one from the same section.

While the Secure Backup prompt reports a problem, the section offers no action:
finish the prompt first, then come back.

## Read while secure backup is still being checked

Once your session is verified, Koushi opens your saved conversations even while
it is still checking Secure Backup, unless that check needs recovery or setup
from you. In that state you are reading what this device saved the last time it
synced.

Two notices describe it, and each appears on its own:

- **Saved conversations.** A notice at the top of the conversation list means
  Koushi has not yet received this run's first sync response. Rooms or messages
  that arrived since this device last synced may be missing or out of date, and
  the unread marks and counts are the last values this device saved. The notice
  goes away when that response arrives.
- **Sending is unavailable until Secure Backup is ready.** A notice beside the
  message box means every send is closed, in every room, encrypted or not: the
  message box and its formatting, mention and emoji buttons, the attachment
  button, thread replies, reactions, edits, forwarding, redactions, pinning and
  unpinning a message, scheduled sends and resending a queued message. While it
  shows, the message menu's **Forward** and the context menu's **Redact** are not
  offered, the **Pinned messages** panel keeps its list but offers no unpin
  button, and a reaction chip keeps its count without responding to a click. A
  menu that was already open when the lock arrived answers with **Secure Backup
  is not ready yet, so nothing was sent.** Opening a pinned message is a read and
  still works. The notice goes away when Secure Backup becomes ready, which can
  happen before or after the conversation list is confirmed.

Opening a saved conversation does not mark it read for you or for your other
clients. Take the offered verification, recovery, or setup action to be able to
send again.

## Recover missing encrypted history

1. Check whether session verification or secure backup setup is still pending.
2. Open **Account Settings → Encryption → Open recovery**. In the
   **Encryption Recovery** form, enter the supported recovery key or security
   phrase and choose **Recover**.
3. Let recovery and synchronization finish, then reopen the affected room.
4. If you have a room-key export from another client, select **Import room keys** under **Key management** in the security settings,
   choose the import file, supply its passphrase, and confirm **Import room keys**.

When a missing key arrives later, from your backup or another device, Koushi
shows the affected messages automatically and makes them searchable; you do not
need to reopen the room.

Recovery only helps when the needed keys are available from your backup, key
file, or another eligible device. A verified session does not guarantee that
all historical messages can be decrypted. **Reset** identity first asks you to
confirm, naming the account whose identity it resets. Avoid resetting identity
or erasing local data as a first troubleshooting step: it can remove access to
keys that exist only on that device.

## Key export and chat export are different

**Key management → Export room keys** saves encryption keys protected by the
chosen passphrase. Select **Export room keys**, choose the destination file,
supply a passphrase, and confirm **Export room keys** in the passphrase dialog.
Import follows the same sequence with **Import room keys** and the passphrase
that protected the original file. Keep both the file and its passphrase secure.

A room-key file is not a readable copy of a conversation. To save a readable
copy of a room's messages, use **Room info → Download history** instead; see
[Download room history](rooms-and-spaces.md#download-room-history). That
folder holds encrypted messages and attachments unencrypted and contains no
room keys.

## Migrate from another app

Encryption keys stay with the client that received them. Once the old app is
signed out or uninstalled, whatever it did not share or back up is gone, so act
while it is still in place. Every route below also needs the **same account** in
both apps: keys from a different account open nothing here.

**Migrate to Koushi** in **Account Settings → Encryption** offers the routes in
the order that works, and the same panel appears next to **Set up secure backup**
on a first sign-in. The first two are the reliable ones: neither needs anything
to be delivered to the old app.

1. **Import an exported key file.** In Element, export your room keys (Settings →
   **Security** → **Export E2E room keys**, or the same menu in Element Web), then
   choose **Import room keys** in Koushi and pick that file. It asks for the
   passphrase you gave the file. This works with no old device, no recovery key,
   and no verification, which is why it is offered first.
2. **Restore with your recovery key.** If you recorded a recovery key or security
   phrase, enter it under **Migrate to Koushi** or **Open recovery**. This
   restores the account's secure backup as it stands, with no other device
   involved.
3. **Import from Element Desktop on this computer.** Koushi asks Element for its
   own room-key export over the Chrome DevTools protocol: it quits Element,
   reopens it on a debugging port bound to this computer, reads the keys in
   memory, imports them, deletes the temporary file that carried them whether the
   import worked or not, and reopens Element. It asks for consent first, it is
   macOS-only, and it is switched off in builds where the flag
   (`KOUSHI_ENABLE_ELEMENT_DESKTOP_IMPORT=1`) is unset.
4. **Verify with another device.** Last resort. The old device stays signed in and
   approves this session, which then receives its keys over an encrypted
   to-device channel. This route is known to stall: the request can fail to reach
   the old app, and while it is missing nothing can be delivered. If no request
   appears after a minute, use route 1 or 2 instead.

**Element X.** Its local data is encrypted with a key Element X keeps in its own
Keychain, which Koushi cannot read, so a phone that still has your history has to
give the keys up itself: use route 4, or export from Element on a desktop and use
route 1. If that phone is no longer available, sign in to Element Web or Element
Desktop with the same account, let the keys arrive there, and then use route 1 or
2 from that client.

**Before you create a new secure backup.** A new backup starts empty. Once it
replaces the previous one, history that only the old backup held cannot be
restored from the new one, and this is easy to do by accident while trying to fix
a missing-history problem. If the old device or phone still exists, try route 1 or
2 first; if a recovery key exists, record it before anything replaces the backup.

**Accounts you only use on the web.** If there is no Element Desktop or Element X
on this computer — a matrix.org account used through `app.element.io`, for
example — open `https://app.element.io/#/settings/security` in a browser, sign in
to the same account, and check **Secure Backup** there. If the account has a
recovery key you no longer hold, that page can reset the backup and show a new
key; a reset abandons history that only the previous key could open, so try
route 1 first and record the new key before returning to Koushi and entering it
under **Open recovery**.

Some history cannot be recovered in Koushi: messages whose keys no remaining
client and no backup holds stay unreadable, and resetting identity or erasing
local data does not bring them back. This is a property of how encrypted history
is shared, not a fault in this app. Setting up secure backup in Koushi keeps
future messages readable on your other devices; for a single message you can also
choose **Request decryption keys for past messages** as described in
[Request missing historical keys](rooms-and-spaces.md#request-missing-historical-keys).

## Understand trust labels

User verification, device verification, and whether sending is allowed describe
different things. See the [User trust model](user-trust-model.md) for the meaning
of **Unverified**, **Verified**, and **Identity reset**.
