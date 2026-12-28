# Search past messages

[User guide and version selection](README.md)

## Search a conversation or several rooms

1. Use the search field at the top of the window.
2. Choose its scope: **All**, **Space**, or **Room/DM**. Select the relevant Space
   or room first when using a narrower scope.
3. Type a search term. Results appear in the Search panel; wait for an active
   search to finish.
4. Select a result to open the matching message in context.

If the app reports **Search term is too short**, enter a longer term. Search
supports Japanese and other CJK text as well as Latin text: text without
spaces between words is found, and full-width and half-width characters match
each other. **Explore** is a
separate public room directory, not message search.

## Why older messages may be missing

Message search uses a local index. The app must retrieve and, for encrypted
rooms, decrypt history before it becomes searchable. Results can grow while
history indexing is running. An empty result does not prove the message is
absent from the server.

Check that the room is not
[left out of the search index](#leave-a-room-or-space-out-of-the-search-index).
Check the scope, use a distinctive phrase from the message, and inspect
**Account Settings → Search history** for that account's indexing status. Use
**App Settings → Search history** to change the shared cross-account background
budget. If the message cannot be decrypted, address
[recovery](security-and-recovery.md#recover-missing-encrypted-history) first.

## Leave a room or Space out of the search index

In the native client you can keep the messages of a room, or of every room in a
Space, out of the local search index. The choice applies to the current account
on this computer.

- **One room or DM:** open **Room info** and find **Message search indexing**.
  Choose **Don't index** to leave the room out, **Index** to index it even when
  its Space is left out, or **Inherit** to follow its Space.
- **A Space:** open **Space info** and turn on **Don't index rooms in this
  Space** under **Message search indexing**. This covers joined rooms in the
  Space and in the Spaces inside it. A room that belongs to several Spaces is
  left out when any of them is.

**Effective state** shows whether the room is indexed now and where that comes
from. While a room is left out, its new messages and its history are not added
to the index and **Search history** does not crawl it. Messages indexed before
you left it out can still be found. Reading, syncing and storing the room do not
change. When you include it again, Koushi reads its history again and the
messages you missed become searchable after a while.

## Manage history indexing

1. Open **Account Settings** from the account icon at the bottom of the left rail.
2. Choose **Search history**.
3. Check the activity summary and **Room index status**. Use the room actions
   to start or stop indexing when available.
4. To change the shared work rate or resume paused work, open **App Settings →
   Search history**. Choose **Standard**, **Fast**, or **Slow**; **Off** pauses
   search crawling and media prefetch across all accounts.
   Newly synced messages become searchable in batches after about **15 minutes**
   in ordinary rooms or **24 hours** in low-priority rooms. The interval starts
   with the first waiting message and continues across restarts. The history
   crawler also catches up older messages after Koushi reopens. The room can
   show as queued during that catch-up. **Index again** re-indexes the room
   from the start.

**Processed** counts timeline events scanned; **indexed** counts searchable
messages. They need not be equal. **Index media captions** and **Index file
names** control those additional searchable fields; this is not a promise to
search text inside attached documents.

**Rebuild search database** clears the local search metadata and queues every
room for a fresh history crawl after confirmation. It does not remove the
encrypted ngram index itself, and the crawl does not re-extract messages that
are already indexed; use it when you want the crawl state reset, and expect
results to be incomplete while it runs. It cannot restore encryption keys or
make inaccessible server history available.
