# Saved messages

[User guide and version selection](README.md)

Save individual messages as personal bookmarks so you can return to them later
from any room or Space. Saved messages are private to your account and are not
visible to other room members.

## Save or remove a message from a conversation

1. Hover over or focus a message in a room or thread timeline.
2. Open the **Message actions** menu (`⋯`).
3. Choose **Save message** to add the message to your saved list, or **Remove
   from saved** if it is already saved.

Koushi waits for your homeserver to confirm the change before updating the
saved state, so a failed network write never appears saved locally. Saving the
same message twice is harmless and keeps its original save time.

## Open the Saved messages view

1. Select **Saved messages** (the bookmark icon beneath **Home**) on the left
   workspace rail.
2. Saved items are listed newest-saved first, showing the conversation name and
   when you saved each item.
3. Select a saved entry to jump to the original message in its conversation.
4. Use **Remove from saved** on an entry to remove it from your list, or
   **Refresh saved messages** to pull updates made on another device.

If you saved a message that was later removed or cannot be located, Koushi
opens the room timeline instead. You can still remove the entry from **Saved
messages** at any time.

## Sync and privacy

Saved messages are stored in your account's private Matrix global
`account_data` (`app.koushi.saved_messages`) so your list stays available after
restarting Koushi and across devices signed in to the same account.

Only the room ID, event ID, and save timestamp are stored in that account-data
entry. Message bodies, attachments, sender names, and room names are never
written to it. Signing out clears the in-memory saved list for that session.

## Related pages

- [Messaging](messaging.md): Reply, react, pin, edit, and manage messages.
- [Search](search.md): Find past messages across conversations.
