import { describe, expect, test } from "vitest";

import { contextMenuItems } from "./contextMenus";

describe("context menu registry", () => {
  test("message menu exposes thread actions and owner-only edit/redact", () => {
    const ownerItems = contextMenuItems({
      kind: "message",
      canManage: true,
      canEdit: true,
      canReply: true,
      hasThread: true,
      senderUserId: "@owner:example.invalid",
      currentUserId: "@owner:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    });
    const guestItems = contextMenuItems({
      kind: "message",
      canManage: false,
      canEdit: false,
      canReply: true,
      hasThread: true,
      senderUserId: "@other:example.invalid",
      currentUserId: "@me:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    });

    expect(ownerItems.map((item) => item.id)).toEqual([
      "replyToMessage",
      "openThread",
      "editMessage",
      "redactMessage"
    ]);
    expect(ownerItems.find((item) => item.id === "redactMessage")).toMatchObject({
      destructive: true
    });
    expect(guestItems.map((item) => item.id)).toEqual([
      "replyToMessage",
      "openThread",
      "ignoreUser",
      "reportUser",
      "reportContent"
    ]);
  });

  test("Edit follows Rust-owned can_edit, not message ownership (#1100)", () => {
    // The row's own action button is gated on `TimelineItem.can_edit`. A menu
    // that used "I sent it" instead offered Edit on messages the hover bar
    // refused to edit.
    const ownButNotEditable = contextMenuItems({
      kind: "message",
      canManage: true,
      canEdit: false,
      canReply: true,
      hasThread: false,
      senderUserId: "@owner:example.invalid",
      currentUserId: "@owner:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    }).map((item) => item.id);

    expect(ownButNotEditable).not.toContain("editMessage");
    expect(ownButNotEditable).toContain("redactMessage");

    const editable = contextMenuItems({
      kind: "message",
      canManage: false,
      canEdit: true,
      canReply: true,
      hasThread: false,
      senderUserId: "@owner:example.invalid",
      currentUserId: "@owner:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    }).map((item) => item.id);

    expect(editable).toContain("editMessage");
  });

  test("message menu exposes normal reply only when the row can be replied to", () => {
    const replyableItems = contextMenuItems({
      kind: "message",
      canEdit: false,
      canManage: false,
      canReply: true,
      hasThread: true,
      senderUserId: "@other:example.invalid",
      currentUserId: "@me:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    }).map((item) => item.id);
    const nonReplyableItems = contextMenuItems({
      kind: "message",
      canEdit: false,
      canManage: false,
      canReply: false,
      hasThread: true,
      senderUserId: "@other:example.invalid",
      currentUserId: "@me:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    }).map((item) => item.id);

    expect(replyableItems[0]).toBe("replyToMessage");
    expect(nonReplyableItems).not.toContain("replyToMessage");
    expect(nonReplyableItems).toContain("openThread");
  });

  test("message menu shows unignore when sender is already ignored", () => {
    const items = contextMenuItems({
      kind: "message",
      canEdit: false,
      canManage: false,
      canReply: true,
      hasThread: false,
      senderUserId: "@other:example.invalid",
      currentUserId: "@me:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: true
    }).map((item) => item.id);

    expect(items).toContain("unignoreUser");
    expect(items).not.toContain("ignoreUser");
  });

  test("room, space, and account menus only include implemented shell actions", () => {
    expect(
      contextMenuItems({
        kind: "room",
        roomId: "!room:example.invalid",
        tags: { favourite: null, low_priority: null }
      }).map((item) => item.id)
    ).toEqual([
      "selectRoom",
      "openRoomInfo",
      "searchInRoom",
      "reportRoom",
      "setRoomFavourite",
      "setRoomLowPriority",
      "markRoomAsUnread",
      "leaveRoom"
    ]);
    expect(contextMenuItems({ kind: "space" }).map((item) => item.id)).toEqual([
      "openSpaceInfo",
      "leaveSpace"
    ]);
    expect(contextMenuItems({ kind: "account" }).map((item) => item.id)).toEqual([
      "openUserSettings"
    ]);
  });

  test("offers the read command only when a verified main-timeline target exists", () => {
    expect(contextMenuItems({ kind: "room", roomId: "!room:example.invalid" }).map((item) => item.id))
      .not.toContain("markRoomAsRead");
    expect(contextMenuItems({ kind: "room", roomId: "!room:example.invalid", canMarkRoomAsRead: true })
      .map((item) => item.id)).toContain("markRoomAsRead");
  });

  test("offers the conversation-wide read command independently of the main-timeline one (#2216)", () => {
    const threadOnly = contextMenuItems({
      kind: "room",
      roomId: "!thread-only:example.invalid",
      canMarkAllAsRead: true
    }).map((item) => item.id);
    expect(threadOnly).toContain("markRoomAndThreadsAsRead");
    expect(threadOnly).not.toContain("markRoomAsRead");
    expect(
      contextMenuItems({ kind: "room", roomId: "!room:example.invalid" }).map((item) => item.id)
    ).not.toContain("markRoomAndThreadsAsRead");
  });

  test("one-to-one DM room menu exposes User info without adding it to group rooms", () => {
    const dmItems = contextMenuItems({
      kind: "room",
      roomId: "!dm:example.invalid",
      tags: { favourite: null, low_priority: null },
      dmUserIds: ["@ada:example.invalid"]
    }).map((item) => item.id);
    const groupItems = contextMenuItems({
      kind: "room",
      roomId: "!group:example.invalid",
      tags: { favourite: null, low_priority: null },
      dmUserIds: []
    }).map((item) => item.id);

    expect(dmItems).toContain("openUserInfo");
    expect(groupItems).not.toContain("openUserInfo");
  });

  test("room tag menu actions reflect Rust-owned tag state", () => {
    expect(
      contextMenuItems({
        kind: "room",
        roomId: "!room:example.invalid",
        tags: { favourite: { order: "0.1" }, low_priority: null }
      }).map((item) => item.id)
    ).toContain("removeRoomFavourite");
    expect(
      contextMenuItems({
        kind: "room",
        roomId: "!room:example.invalid",
        tags: { favourite: null, low_priority: { order: "0.9" } }
      }).map((item) => item.id)
    ).toContain("removeRoomLowPriority");
  });

  test("room and DM menus end with a confirmation-gated leave action (#373)", () => {
    // The leave backend already existed end to end; only the menu action was
    // missing. DM copy differs, but both ids drive the same Matrix room-leave.
    const roomItems = contextMenuItems({
      kind: "room",
      roomId: "!room:example.invalid"
    });
    const roomLast = roomItems[roomItems.length - 1];
    expect(roomLast.id).toBe("leaveRoom");
    expect(roomLast.labelMessageId).toBe("context.leaveRoom");
    expect(roomLast.destructive).toBe(true);

    const dmItems = contextMenuItems({
      kind: "room",
      roomId: "!dm:example.invalid",
      dmUserIds: ["@dm:example.invalid"]
    });
    const dmLast = dmItems[dmItems.length - 1];
    expect(dmLast.id).toBe("leaveRoom");
    expect(dmLast.labelMessageId).toBe("context.leaveConversation");
    expect(dmLast.destructive).toBe(true);

    // Space handling stays separate: this must not become the room action.
    expect(
      contextMenuItems({ kind: "space" }).map((item) => item.id)
    ).toContain("leaveSpace");
    expect(
      contextMenuItems({ kind: "space" }).map((item) => item.id)
    ).not.toContain("leaveRoom");
  });

  test("Space child-member menus expose Invite to Space only when available", () => {
    const available = contextMenuItems({
      kind: "spaceMember",
      spaceId: "!space:example.invalid",
      userId: "@child:example.invalid",
      generation: 4,
      canInvite: true,
      invitePending: false,
      operationPending: false
    });
    const permissionDenied = contextMenuItems({
      kind: "spaceMember",
      spaceId: "!space:example.invalid",
      userId: "@child:example.invalid",
      generation: 4,
      canInvite: false,
      invitePending: false,
      operationPending: false
    });
    const pending = contextMenuItems({
      kind: "spaceMember",
      spaceId: "!space:example.invalid",
      userId: "@child:example.invalid",
      generation: 4,
      canInvite: true,
      invitePending: true,
      operationPending: false
    });
    const operationPending = contextMenuItems({
      kind: "spaceMember",
      spaceId: "!space:example.invalid",
      userId: "@child:example.invalid",
      generation: 4,
      canInvite: true,
      invitePending: false,
      operationPending: true
    });

    expect(available.map((item) => item.id)).toEqual(["inviteUserToSpace"]);
    expect(permissionDenied).toEqual([]);
    expect(pending).toEqual([]);
    expect(operationPending).toEqual([]);
  });
  test("selected text offers Copy and web search first, and nothing else is needed (#1155)", () => {
    const items = contextMenuItems({
      kind: "message",
      canManage: false,
      canEdit: false,
      canReply: true,
      hasThread: false,
      senderUserId: "@sender:example.invalid",
      currentUserId: "@me:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false,
      selectedText: "Second phrase."
    });

    expect(items.slice(0, 2).map((item) => item.id)).toEqual([
      "copySelectedText",
      "searchWebForSelectedText"
    ]);
    expect(items.map((item) => item.id)).toContain("replyToMessage");
  });

  test("a selection without a server identity still offers the text actions (#1155)", () => {
    const items = contextMenuItems({
      kind: "message",
      canManage: false,
      canEdit: false,
      canReply: false,
      hasThread: false,
      senderUserId: "",
      currentUserId: "@me:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "",
      isIgnored: false,
      selectedText: "Local echo text"
    });

    expect(items.map((item) => item.id)).toEqual([
      "copySelectedText",
      "searchWebForSelectedText"
    ]);
  });

  test("no selection leaves the message menu unchanged (#1155)", () => {
    const base = {
      kind: "message" as const,
      canManage: true,
      canEdit: true,
      canReply: true,
      hasThread: true,
      senderUserId: "@owner:example.invalid",
      currentUserId: "@owner:example.invalid",
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      isIgnored: false
    };

    expect(contextMenuItems({ ...base }).map((item) => item.id)).toEqual(
      contextMenuItems({ ...base, selectedText: "" }).map((item) => item.id)
    );
    expect(contextMenuItems({ ...base }).map((item) => item.id)).not.toContain(
      "copySelectedText"
    );
  });

  test("account tab menus match what the tab's account can do (#1504)", () => {
    const ids = (status: Parameters<typeof contextMenuItems>[0] & { kind: "accountTab" }) =>
      contextMenuItems(status).map((item) => item.id);
    expect(ids({ kind: "accountTab", status: "ready" })).toEqual([
      "accountTabSettings",
      "accountTabSignOut",
      "accountTabSignOutAndRemove"
    ]);
    expect(ids({ kind: "accountTab", status: "needsVerification" })).toEqual([
      "accountTabSettings",
      "accountTabSignOut",
      "accountTabSignOutAndRemove"
    ]);
    expect(ids({ kind: "accountTab", status: "error" })).toEqual([
      "accountTabSignOut",
      "accountTabSignOutAndRemove"
    ]);
    expect(ids({ kind: "accountTab", status: "signedOut" })).toEqual([
      "accountTabSignInAgain",
      "accountTabRemove"
    ]);
    for (const status of ["addAccount", "restoring", "authenticating", "loggingOut"] as const) {
      expect(ids({ kind: "accountTab", status })).toEqual([]);
    }
  });
});
