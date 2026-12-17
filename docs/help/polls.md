# Polls

[User guide and version selection](README.md)

Create interactive Matrix polls (MSC3381) directly inside any room you can write
to, collect votes with live tallies, and end polls to lock in final results.

## Create a poll

1. Open the room where you want to start a poll.
2. Select the **+** button (`More actions`) next to the message composer.
3. Choose **Create poll**.
4. Enter the **Question** and choose the **Poll type**:
   - **Open poll (live results)**: Shows vote counts live as people vote.
   - **Closed poll (results hidden until ended)**: Keeps vote tallies hidden until the poll ends.
5. Fill in between 2 and 20 answer **Options** (use **Add option** to add more).
6. Choose how many **Selections allowed** voters may make, up to the number of
   filled options.
7. Select **Create** to send the poll to the room.

## Vote in a poll

- Select any option button in the poll bubble to cast your vote.
- When the poll allows one selection, selecting a different option replaces
  your previous vote.
- When the poll allows multiple selections, each selection is added to your
  vote until you reach the limit. Select a chosen option again to remove it
  only if another option remains selected. Selecting your last remaining option
  again leaves your vote unchanged.
- In an **Open poll (live results)**, option bars and vote counts update from
  your homeserver as votes arrive.
- In a **Closed poll (results hidden until ended)**, your own selection is
  highlighted for you while counts remain hidden until the poll ends.

## End a poll

- If you created the poll, select **End poll** at the bottom of the poll bubble.
- Ending a poll locks voting for everyone in the room, reveals the final
  results (including for undisclosed polls), and highlights the winning option
  or options.

## Related pages

- [Messaging](messaging.md): Send text and files, edit messages, reply, and use threads.
- [Rooms and Spaces](rooms-and-spaces.md): Navigate rooms and manage permissions.
