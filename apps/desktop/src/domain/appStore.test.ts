import { beforeEach, describe, expect, test, vi } from "vitest";

import {
  applyAppStoreDelta,
  applyAppStoreDeltas,
  applyDeltaToState,
  applySnapshotToState,
  clearAppStoreSnapshot,
  getAppStoreDeltaStats,
  getAppStoreSnapshot,
  selectForwardDestinations,
  selectMentionCandidates,
  selectSnapshot,
  setAppStoreSnapshot,
  useAppStore
} from "./appStore";
import type { DesktopSnapshot } from "./types";
import { COMPOSER_DRAFT_REVISION_ZERO } from "./composerDraftRevision";
import generatedCoreEvents from "./coreEvents.generated.json";

describe("appStore projection cache", () => {
  beforeEach(() => {
    clearAppStoreSnapshot();
  });

  test("an unrelated Rust delta keeps the open contact security details (#1024)", () => {
    const previous = makeSnapshot();
    const contactSecurity = {
      user_id: "@contact:example.invalid",
      load: { kind: "loaded" as const, request_id: 7 },
      summary: null,
      verification_busy: false
    };
    previous.state.domain.contact_security = contactSecurity;
    // The Rust-generated wire shape of a delta that changes only another slice.
    const delta = generatedCoreEvents.stateDeltaSearchCrawlerQueued as unknown as Parameters<
      typeof applyDeltaToState
    >[1];

    const projected = applyDeltaToState(previous, delta);

    expect(projected).not.toBeNull();
    expect(projected?.state.domain.contact_security).toEqual(contactSecurity);
  });

  test("keeps identical-by-value snapshot references stable", () => {
    const previous = makeSnapshot();
    const next = structuredClone(previous);

    const projected = applySnapshotToState(previous, next);

    expect(projected).toBe(previous);
  });

  test("keeps unrelated slices stable when search crawler changes", () => {
    const previous = makeSnapshot();
    const next = structuredClone(previous);
    next.state.domain.search_crawler = {
      rooms: {
        "!room-crawler:example.invalid": { kind: "running", processed: 3, indexed: 2 }
      },
      last_active: {
        room_id: "!room-crawler:example.invalid",
        updated_at_ms: 1_800_000_000_000,
        status: "running",
        processed: 3,
        indexed: 2
      }
    };

    const projected = applySnapshotToState(previous, next);

    expect(projected).not.toBe(previous);
    expect(projected).not.toBeNull();
    if (!projected) {
      throw new Error("expected projected snapshot");
    }
    expect(projected.state).not.toBe(previous.state);
    expect(projected.state.domain).not.toBe(previous.state.domain);
    expect(projected.state.ui).toBe(previous.state.ui);
    expect(projected.sidebar).toBe(previous.sidebar);
    expect(projected.timeline).toBe(previous.timeline);
    expect(projected.thread).toBe(previous.thread);
    expect(projected.state.domain.rooms).toBe(previous.state.domain.rooms);
    expect(projected.state.domain.profile).toBe(previous.state.domain.profile);
  });

  test("merges activity row replacements without replacing stream metadata", () => {
    const previous = makeSnapshot();
    const row = {
      kind: "event" as const,
      room_id: "!room-activity:example.invalid",
      room_label: "Activity Room",
      timestamp_ms: 1,
      unread: true,
      highlight: false,
      context_label: "",
      event_id: "$activity:example.invalid",
      thread_root_event_id: null,
      sender_id: "@user:example.invalid",
      sender_label: "User",
      sender_avatar: null,
      preview: "old"
    };
    previous.state.domain.activity = {
      kind: "open",
      active_tab: "recent",
      recent: { rows: [row], next_batch: null, resolution: { kind: "idle" } },
      unread: { rows: [], next_batch: null, resolution: { kind: "idle" } },
      mark_read: { kind: "idle" }
    };
    const replacement = { ...row, preview: "new" };
    const projected = applyDeltaToState(previous, {
      generation: 1,
      changed: {
        state: {
          domain: {
            activity_recent_rows_by_id: {
              "event:$activity:example.invalid": replacement
            }
          }
        }
      }
    });

    expect(projected).not.toBeNull();
    if (!projected) return;
    expect(projected.state.domain.activity.kind).toBe("open");
    if (projected.state.domain.activity.kind !== "open") return;
    expect(projected.state.domain.activity.recent.rows).toEqual([replacement]);
    expect(projected.state.domain.activity.recent.next_batch).toBeNull();
    expect(projected.state.domain.activity.unread.rows).toEqual([]);
  });

  test("keeps domain, sidebar, timeline, and thread stable when the composer draft changes", () => {
    const previous = makeSnapshot();
    const next = structuredClone(previous);
    next.state.ui.timeline.composer.draft = "updated draft";

    const projected = applySnapshotToState(previous, next);

    expect(projected).not.toBe(previous);
    expect(projected).not.toBeNull();
    if (!projected) {
      throw new Error("expected projected snapshot");
    }
    expect(projected.state).not.toBe(previous.state);
    expect(projected.state.ui).not.toBe(previous.state.ui);
    expect(projected.state.domain).toBe(previous.state.domain);
    expect(projected.sidebar).toBe(previous.sidebar);
    expect(projected.timeline).toBe(previous.timeline);
    expect(projected.thread).toBe(previous.thread);
  });

  test("resets the projected snapshot to null", () => {
    setAppStoreSnapshot(makeSnapshot());
    expect(getAppStoreSnapshot()).not.toBeNull();

    setAppStoreSnapshot(null);

    expect(getAppStoreSnapshot()).toBeNull();
    expect(useAppStore.getState().snapshot).toBeNull();
  });

  test("keeps selector output stable across unrelated updates", () => {
    const previous = makeSnapshot();
    setAppStoreSnapshot(previous);

    const firstForwardDestinations = selectForwardDestinations({ snapshot: previous });
    const firstMentionCandidates = selectMentionCandidates(
      { snapshot: previous },
      "!room:example.invalid",
      "main"
    );

    const next = structuredClone(previous);
    next.state.domain.search_crawler = {
      rooms: {
        "!room-crawler:example.invalid": { kind: "queued" }
      },
      last_active: {
        room_id: "!room-crawler:example.invalid",
        updated_at_ms: 1_800_000_000_000,
        status: "queued",
        processed: 0,
        indexed: 0
      }
    };
    setAppStoreSnapshot(next);

    const secondSnapshot = getAppStoreSnapshot();
    expect(secondSnapshot).not.toBeNull();
    if (!secondSnapshot) {
      return;
    }

    expect(selectForwardDestinations({ snapshot: secondSnapshot })).toBe(firstForwardDestinations);
    expect(
      selectMentionCandidates({ snapshot: secondSnapshot }, "!room:example.invalid", "main")
    ).toBe(firstMentionCandidates);
  });

  test("keeps mention output stable when rooms or account-wide profiles change", () => {
    const previous = makeSnapshot();
    setAppStoreSnapshot(previous);

    const firstForwardDestinations = selectForwardDestinations({ snapshot: previous });
    const firstMentionCandidates = selectMentionCandidates(
      { snapshot: previous },
      "!room:example.invalid",
      "main"
    );

    const roomsChanged = structuredClone(previous);
    roomsChanged.state.domain.rooms = [
      ...roomsChanged.state.domain.rooms,
      {
        room_id: "!room-delta:example.invalid",
        display_name: "Delta Room",
        display_label: "Delta Room",
        original_display_label: "Delta Room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: false
      }
    ];
    setAppStoreSnapshot(roomsChanged);
    const afterRoomsChange = getAppStoreSnapshot();
    expect(afterRoomsChange).not.toBeNull();
    if (!afterRoomsChange) {
      return;
    }
    expect(selectForwardDestinations({ snapshot: afterRoomsChange })).not.toBe(
      firstForwardDestinations
    );
    expect(
      selectMentionCandidates({ snapshot: afterRoomsChange }, "!room:example.invalid", "main")
    ).toBe(firstMentionCandidates);

    const usersChanged = structuredClone(afterRoomsChange);
    usersChanged.state.domain.profile.users["@delta-user:example.invalid"] = {
      user_id: "@delta-user:example.invalid",
      display_name: "Delta User",
      display_label: "Delta User",
      original_display_label: "Delta User",
      mention_search_terms: ["delta", "@delta-user:example.invalid"],
      avatar: null
    };
    setAppStoreSnapshot(usersChanged);
    const afterUsersChange = getAppStoreSnapshot();
    expect(afterUsersChange).not.toBeNull();
    if (!afterUsersChange) {
      return;
    }
    expect(selectForwardDestinations({ snapshot: afterUsersChange })).toBe(
      selectForwardDestinations({ snapshot: afterRoomsChange })
    );
    expect(
      selectMentionCandidates({ snapshot: afterUsersChange }, "!room:example.invalid", "main")
    ).toBe(
      firstMentionCandidates
    );
  });

  test("projects the exact room and surface candidates with avatars and permission-aware @room", () => {
    const snapshot = makeSnapshot();
    const avatar = {
      mxc_uri: "mxc://example.invalid/alice",
      thumbnail: { kind: "notRequested" as const }
    };
    snapshot.state.domain.mention_candidates.targets = [
      {
        room_id: "!room:example.invalid",
        generation: 1,
        request_id: 7,
        query: "ali",
        surface: "main",
        completeness: "complete",
        candidates: [
          {
            user_id: "@alice:example.invalid",
            display_label: "Alice",
            original_display_label: "Alice",
            avatar,
            membership: "invited"
          }
        ],
        room_mention_allowed: "allowed",
        failure_kind: null
      },
      {
        room_id: "!other:example.invalid",
        generation: 1,
        request_id: 8,
        query: "",
        surface: "thread",
        completeness: "complete",
        candidates: [
          {
            user_id: "@mallory:example.invalid",
            display_label: "Mallory",
            original_display_label: "Mallory",
            avatar: null,
            membership: "joined"
          }
        ],
        room_mention_allowed: "denied",
        failure_kind: null
      }
    ];

    const candidates = selectMentionCandidates(
      { snapshot },
      "!room:example.invalid",
      "main"
    );

    expect(candidates).toContainEqual(
      expect.objectContaining({
        key: "@alice:example.invalid",
        membership: "invited",
        avatar,
        target: expect.objectContaining({ kind: "user", user_id: "@alice:example.invalid" })
      })
    );
    expect(candidates.map((candidate) => candidate.key)).toEqual([
      "@alice:example.invalid",
      "roomMention"
    ]);
    expect(candidates).toContainEqual(
      expect.objectContaining({
        key: "roomMention",
        label: "@room",
        target: { kind: "roomMention", display_label: "room" }
      })
    );
    expect(
      selectMentionCandidates({ snapshot }, "!other:example.invalid", "main")
    ).toEqual([]);
    expect(
      selectMentionCandidates({ snapshot }, "!other:example.invalid", "thread").map(
        (candidate) => candidate.key
      )
    ).toEqual(["@mallory:example.invalid"]);
  });

  test("fails closed instead of using account-wide profiles", () => {
    const snapshot = makeSnapshot();
    snapshot.state.domain.profile.users["@global-only:example.invalid"] = {
      user_id: "@global-only:example.invalid",
      display_name: "Global only",
      display_label: "Global only",
      original_display_label: "Global only",
      mention_search_terms: ["global"],
      avatar: null
    };

    expect(
      selectMentionCandidates({ snapshot }, "!room:example.invalid", "main")
    ).toEqual([]);
  });

  test("consumes two-person and group DM joined-member projections without special-case limits", () => {
    const snapshot = makeSnapshot();
    const candidate = (userId: string, label: string) => ({
      user_id: userId,
      display_label: label,
      original_display_label: label,
      avatar: null,
      membership: "joined" as const
    });
    snapshot.state.domain.mention_candidates.targets = [
      {
        room_id: "!two-person-dm:example.invalid",
        generation: 1,
        request_id: 20,
        query: "",
        surface: "main",
        completeness: "complete",
        candidates: [
          candidate("@self:example.invalid", "Me"),
          candidate("@peer:example.invalid", "Peer")
        ],
        room_mention_allowed: "denied",
        failure_kind: null
      },
      {
        room_id: "!group-dm:example.invalid",
        generation: 1,
        request_id: 21,
        query: "",
        surface: "main",
        completeness: "complete",
        candidates: [
          candidate("@self:example.invalid", "Me"),
          candidate("@peer-a:example.invalid", "Peer A"),
          candidate("@peer-b:example.invalid", "Peer B")
        ],
        room_mention_allowed: "denied",
        failure_kind: null
      }
    ];

    expect(
      selectMentionCandidates(
        { snapshot },
        "!two-person-dm:example.invalid",
        "main"
      ).map((item) => item.key)
    ).toEqual(["@self:example.invalid", "@peer:example.invalid"]);
    expect(
      selectMentionCandidates({ snapshot }, "!group-dm:example.invalid", "main").map(
        (item) => item.key
      )
    ).toEqual([
      "@self:example.invalid",
      "@peer-a:example.invalid",
      "@peer-b:example.invalid"
    ]);
  });

  test("notifies selector subscribers only when the selected slice changes", () => {
    const previous = makeSnapshot();
    setAppStoreSnapshot(previous);

    const listener = vi.fn();
    const unsubscribe = useAppStore.subscribe(
      (state) => selectSnapshot(state)?.state.domain.profile.users,
      listener
    );
    listener.mockClear();

    const next = structuredClone(previous);
    next.state.domain.search_crawler = {
      rooms: {
        "!room-crawler:example.invalid": { kind: "running", processed: 1, indexed: 1 }
      },
      last_active: {
        room_id: "!room-crawler:example.invalid",
        updated_at_ms: 1_800_000_000_000,
        status: "running",
        processed: 1,
        indexed: 1
      }
    };
    setAppStoreSnapshot(next);
    expect(listener).not.toHaveBeenCalled();

    const usersChanged = structuredClone(next);
    usersChanged.state.domain.profile.users["@epsilon-user:example.invalid"] = {
      user_id: "@epsilon-user:example.invalid",
      display_name: "Epsilon User",
      display_label: "Epsilon User",
      original_display_label: "Epsilon User",
      mention_search_terms: ["epsilon", "@epsilon-user:example.invalid"],
      avatar: null
    };
    setAppStoreSnapshot(usersChanged);
    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
  });

  test("applies state deltas while preserving unchanged slice references", () => {
    const previous = makeSnapshot();
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            search_crawler: {
              rooms: {
                "!room-crawler:example.invalid": {
                  kind: "running" as const,
                  processed: 4,
                  indexed: 3
                }
              },
              last_active: {
                room_id: "!room-crawler:example.invalid",
                updated_at_ms: 1_800_000_000_000,
                status: "running" as const,
                processed: 4,
                indexed: 3
              }
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected).not.toBe(previous);
    expect(projected).not.toBeNull();
    if (!projected) {
      throw new Error("expected projected snapshot");
    }
    expect(projected.state.domain.search_crawler).toEqual(delta.changed.state.domain.search_crawler);
    expect(projected.state.domain.rooms).toBe(previous.state.domain.rooms);
    expect(projected.state.ui).toBe(previous.state.ui);
    expect(projected.sidebar).toBe(previous.sidebar);
  });

  test("merges search-crawler room deltas without replacing the whole slice", () => {
    const previous = makeSnapshot();
    const oldRoom = { kind: "running" as const, processed: 1, indexed: 0 };
    previous.state.domain.search_crawler.rooms["!old-crawler:example.invalid"] = oldRoom;
    const nextRoom = { kind: "completed" as const, indexed: 4 };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            search_crawler_rooms_by_id: {
              "!old-crawler:example.invalid": null,
              "!new-crawler:example.invalid": nextRoom
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.search_crawler.rooms).toEqual({
      "!new-crawler:example.invalid": nextRoom
    });
    expect(projected?.state.domain.search_crawler).not.toBe(previous.state.domain.search_crawler);
    expect(projected?.state.domain.rooms).toBe(previous.state.domain.rooms);
  });

  test("merges search-crawler last-active deltas without replacing room state", () => {
    const previous = makeSnapshot();
    const oldRoom = { kind: "running" as const, processed: 1, indexed: 0 };
    previous.state.domain.search_crawler.rooms["!crawler:example.invalid"] = oldRoom;
    previous.state.domain.search_crawler.last_active = {
      room_id: "!crawler:example.invalid",
      updated_at_ms: 1_800_000_000_000,
      status: "running",
      processed: 1,
      indexed: 0
    };
    const nextLastActive = {
      room_id: "!crawler:example.invalid",
      updated_at_ms: 1_800_000_001_000,
      status: "completed" as const,
      processed: 4,
      indexed: 3
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            search_crawler_last_active: nextLastActive
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.search_crawler.last_active).toEqual(nextLastActive);
    expect(projected?.state.domain.search_crawler.rooms).toBe(
      previous.state.domain.search_crawler.rooms
    );
    expect(projected?.state.domain.search_crawler).not.toBe(
      previous.state.domain.search_crawler
    );
  });

  test("merges live-signal presence deltas without replacing room state", () => {
    const previous = makeSnapshot();
    const oldRoom = {
      receipts_by_event: {},
      fully_read_event_id: null,
      focused_receipts_by_event: {},
      thread_receipts_by_event: {},
      typing_user_ids: [],
      typing_users: []
    };
    previous.state.domain.live_signals.rooms["!room:example.invalid"] = oldRoom;
    previous.state.domain.live_signals.presence["@reader:example.invalid"] = "away";
    previous.state.domain.live_signals.presence["@new-reader:example.invalid"] = "offline";
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            live_signals_presence_by_user: {
              "@reader:example.invalid": "online" as const,
              "@new-reader:example.invalid": null
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.live_signals.presence).toEqual({
      "@reader:example.invalid": "online"
    });
    expect(projected?.state.domain.live_signals.rooms).toBe(
      previous.state.domain.live_signals.rooms
    );
    expect(projected?.state.domain.live_signals).not.toBe(
      previous.state.domain.live_signals
    );
  });

  test("merges room-local live-signal deltas without replacing the whole slice", () => {
    const previous = makeSnapshot();
    const oldRoom = {
      receipts_by_event: {},
      fully_read_event_id: null,
      focused_receipts_by_event: {},
      thread_receipts_by_event: {},
      typing_user_ids: [],
      typing_users: []
    };
    previous.state.domain.live_signals.rooms["!old:example.invalid"] = oldRoom;
    const nextRoom = {
      receipts_by_event: {},
      fully_read_event_id: "$event:example.invalid",
      focused_receipts_by_event: {},
      thread_receipts_by_event: {},
      typing_user_ids: [],
      typing_users: []
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            live_signals_rooms: {
              "!old:example.invalid": null,
              "!new:example.invalid": nextRoom
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.live_signals.rooms).toEqual({
      "!new:example.invalid": nextRoom
    });
    expect(projected?.state.domain.live_signals).not.toBe(previous.state.domain.live_signals);
    expect(projected?.state.domain.profile).toBe(previous.state.domain.profile);
  });

  test("merges room live-signal metadata without replacing receipt events", () => {
    const previous = makeSnapshot();
    const room = {
      receipts_by_event: {
        "$event:example.invalid": { readers: [], total_count: 1, overflow_count: 0 }
      },
      fully_read_event_id: null,
      focused_receipts_by_event: {},
      thread_receipts_by_event: {},
      typing_user_ids: [],
      typing_users: []
    };
    previous.state.domain.live_signals.rooms["!room:example.invalid"] = room;
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            live_signals_room_metadata_by_id: {
              "!room:example.invalid": {
                fully_read_event_id: "$read:example.invalid",
                typing_user_ids: ["@typing:example.invalid"],
                typing_users: []
              }
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.live_signals.rooms["!room:example.invalid"]).toEqual({
      ...room,
      fully_read_event_id: "$read:example.invalid",
      typing_user_ids: ["@typing:example.invalid"]
    });
    expect(
      projected?.state.domain.live_signals.rooms["!room:example.invalid"].receipts_by_event
    ).toBe(room.receipts_by_event);
  });

  test("merges receipt-event deltas without replacing unrelated room events", () => {
    const previous = makeSnapshot();
    const oldRoom = {
      receipts_by_event: {
        "$changed:example.invalid": { readers: [], total_count: 1, overflow_count: 0 },
        "$removed:example.invalid": { readers: [], total_count: 2, overflow_count: 0 }
      },
      fully_read_event_id: null,
      focused_receipts_by_event: {},
      thread_receipts_by_event: {},
      typing_user_ids: [],
      typing_users: []
    };
    const unrelatedRoom = {
      receipts_by_event: {},
      fully_read_event_id: null,
      focused_receipts_by_event: {},
      thread_receipts_by_event: {},
      typing_user_ids: [],
      typing_users: []
    };
    previous.state.domain.live_signals.rooms["!room:example.invalid"] = oldRoom;
    previous.state.domain.live_signals.rooms["!other:example.invalid"] = unrelatedRoom;
    const changed = {
      readers: [],
      total_count: 3,
      overflow_count: 0
    };
    const added = {
      readers: [],
      total_count: 4,
      overflow_count: 0
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            live_signals_receipts_by_room_event: {
              "!room:example.invalid": {
                "$changed:example.invalid": changed,
                "$removed:example.invalid": null,
                "$added:example.invalid": added
              }
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.live_signals.rooms["!room:example.invalid"]).toEqual({
      ...oldRoom,
      receipts_by_event: {
        "$changed:example.invalid": changed,
        "$added:example.invalid": added
      }
    });
    expect(projected?.state.domain.live_signals.rooms["!other:example.invalid"]).toBe(
      unrelatedRoom
    );
    expect(projected?.state.domain.live_signals.rooms).not.toBe(
      previous.state.domain.live_signals.rooms
    );
  });

  test("merges scoped receipt deltas without crossing receipt scopes", () => {
    const previous = makeSnapshot();
    const room = {
      receipts_by_event: {},
      fully_read_event_id: null,
      focused_receipts_by_event: {
        "$target:example.invalid": {
          "$changed:example.invalid": { readers: [], total_count: 1, overflow_count: 0 },
          "$removed:example.invalid": { readers: [], total_count: 2, overflow_count: 0 }
        }
      },
      thread_receipts_by_event: {
        "$root:example.invalid": {
          "$changed:example.invalid": { readers: [], total_count: 9, overflow_count: 0 }
        }
      },
      typing_user_ids: [],
      typing_users: []
    };
    previous.state.domain.live_signals.rooms["!room:example.invalid"] = room;
    const focused = { readers: [], total_count: 3, overflow_count: 0 };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            live_signals_focused_receipts_by_room_event: {
              "!room:example.invalid": {
                "$target:example.invalid": {
                  "$changed:example.invalid": focused,
                  "$removed:example.invalid": null
                }
              }
            },
            live_signals_thread_receipts_by_room_event: {
              "!room:example.invalid": {
                "$root:example.invalid": {
                  "$changed:example.invalid": { readers: [], total_count: 10, overflow_count: 0 }
                }
              }
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);
    const projectedRoom = projected?.state.domain.live_signals.rooms["!room:example.invalid"];

    expect(projectedRoom?.focused_receipts_by_event).toEqual({
      "$target:example.invalid": { "$changed:example.invalid": focused }
    });
    expect(projectedRoom?.thread_receipts_by_event).toEqual({
      "$root:example.invalid": {
        "$changed:example.invalid": { readers: [], total_count: 10, overflow_count: 0 }
      }
    });
    expect(projectedRoom?.receipts_by_event).toBe(room.receipts_by_event);
  });

  test("merges one room profile-user delta without replacing other rooms", () => {
    const previous = makeSnapshot();
    const userId = "@alpha-user:example.invalid";
    previous.state.domain.profile.room_users["!room-alpha:example.invalid"] = {
      [userId]: previous.state.domain.profile.users[userId]
    };
    const updatedUser = {
      ...previous.state.domain.profile.users[userId],
      display_label: "Room Alpha User"
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            profile_room_users_by_room: {
              "!room-alpha:example.invalid": { [userId]: updatedUser }
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(
      projected?.state.domain.profile.room_users["!room-alpha:example.invalid"][userId]
    ).toEqual(updatedUser);
    expect(projected?.state.domain.profile.room_users).not.toBe(
      previous.state.domain.profile.room_users
    );
  });

  test("merges one global profile-user delta without replacing profile state", () => {
    const previous = makeSnapshot();
    const userId = "@alpha-user:example.invalid";
    const updatedUser = {
      ...previous.state.domain.profile.users[userId],
      display_label: "Renamed Alpha User"
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            profile_users_by_id: {
              [userId]: updatedUser
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.profile.users[userId]).toEqual(updatedUser);
    expect(projected?.state.domain.profile).not.toBe(previous.state.domain.profile);
    expect(projected?.state.domain.profile.room_users).toBe(
      previous.state.domain.profile.room_users
    );
  });

  test("merges profile scalar and local collection deltas independently", () => {
    const previous = makeSnapshot();
    const userId = "@delta-user:example.invalid";
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            profile_own: { display_name: "Own User", avatar: null },
            profile_local_aliases_by_id: { [userId]: "Alias" },
            profile_ignored_user_ids_by_id: { [userId]: true },
            profile_local_alias_update: { kind: "saving" as const, request_id: 7 },
            profile_ignored_user_update: { kind: "saving" as const, request_id: 8 },
            profile_update: {
              kind: "settingDisplayName" as const,
              request_id: 9,
              display_name: "Own User"
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.profile.own.display_name).toBe("Own User");
    expect(projected?.state.domain.profile.local_aliases[userId]).toBe("Alias");
    expect(projected?.state.domain.profile.ignored_user_ids).toContain(userId);
    expect(projected?.state.domain.profile.local_alias_update).toEqual({
      kind: "saving",
      request_id: 7
    });
    expect(projected?.state.domain.profile.ignored_user_update).toEqual({
      kind: "saving",
      request_id: 8
    });
    expect(projected?.state.domain.profile.update).toEqual({
      kind: "settingDisplayName",
      request_id: 9,
      display_name: "Own User"
    });
    expect(projected?.state.domain.profile.users).toBe(previous.state.domain.profile.users);
    expect(projected?.state.domain.profile.room_users).toBe(
      previous.state.domain.profile.room_users
    );
  });

  test("merges space-local room-list deltas without replacing unchanged spaces", () => {
    const previous = makeSnapshot();
    const updatedSpace = {
      ...previous.state.domain.spaces[0],
      display_name: "Renamed Space"
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            spaces_by_id: {
              [updatedSpace.space_id]: updatedSpace
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.spaces[0]).toEqual(updatedSpace);
    expect(projected?.state.domain.spaces).not.toBe(previous.state.domain.spaces);
  });

  test("merges room policy maps without replacing unrelated entries", () => {
    const previous = makeSnapshot();
    previous.state.domain.room_notification_settings["!room-alpha:example.invalid"] = {
      mode: { kind: "all" },
      operation: { kind: "idle" as const }
    };
    previous.state.domain.room_interactions["!room-alpha:example.invalid"] = {
      pinned_events: [],
      pin_operation: { kind: "idle" }
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            room_notification_settings_by_id: {
              "!room-alpha:example.invalid": {
                mode: { kind: "mentions" as const },
                operation: { kind: "idle" as const }
              }
            },
            room_interactions_by_id: {
              "!room-alpha:example.invalid": {
                pinned_events: [],
                pin_operation: { kind: "idle" as const }
              }
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.room_notification_settings["!room-alpha:example.invalid"].mode)
      .toEqual({ kind: "mentions" });
    expect(projected?.state.domain.room_interactions["!room-alpha:example.invalid"]).toEqual({
      pinned_events: [],
      pin_operation: { kind: "idle" }
    });
  });

  test("merges invite-local room-list deltas without replacing unchanged invites", () => {
    const previous = makeSnapshot();
    const invite = {
      room_id: "!invite:example.invalid",
      display_name: "Invite",
      avatar: null,
      topic: null,
      inviter_display_name: "Inviter",
      inviter_user_id: "@inviter:example.invalid",
      is_dm: false,
      is_space: false
    };
    previous.state.domain.invites.push(invite);
    const updatedInvite = { ...invite, topic: "Updated topic" };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            invites_by_id: {
              [updatedInvite.room_id]: updatedInvite
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.invites[0]).toEqual(updatedInvite);
    expect(projected?.state.domain.invites).not.toBe(previous.state.domain.invites);
  });

  test("removes a room from a scoped room-list delta", () => {
    const previous = makeSnapshot();
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            rooms_by_id: {
              "!room-alpha:example.invalid": null
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.rooms.map((room) => room.room_id)).toEqual([
      "!room-beta:example.invalid"
    ]);
  });

  test("merges room-local room-list deltas without replacing unchanged rooms", () => {
    const previous = makeSnapshot();
    const updatedRoom = {
      ...previous.state.domain.rooms[0],
      unread_count: 4
    };
    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            rooms_by_id: {
              [updatedRoom.room_id]: updatedRoom
            }
          }
        }
      }
    };

    const projected = applyDeltaToState(previous, delta);

    expect(projected?.state.domain.rooms[0]).toEqual(updatedRoom);
    expect(projected?.state.domain.rooms[1]).toBe(previous.state.domain.rooms[1]);
    expect(projected?.state.domain.rooms).not.toBe(previous.state.domain.rooms);
  });

  test("applies reconnecting and recovered sync state deltas", () => {
    const snapshot = makeSnapshot();
    setAppStoreSnapshot(snapshot);

    expect(
      applyAppStoreDelta({
        generation: 1,
        changed: {
          state: {
            domain: {
              sync: { reconnecting: "network_offline" }
            }
          }
        }
      })
    ).toBe(true);
    expect(getAppStoreSnapshot()?.state.domain.sync).toEqual({
      reconnecting: "network_offline"
    });

    expect(
      applyAppStoreDelta({
        generation: 2,
        changed: {
          state: {
            domain: {
              sync: "running"
            }
          }
        }
      })
    ).toBe(true);

    const recovered = getAppStoreSnapshot();
    expect(recovered?.state.domain.sync).toBe("running");
    expect(recovered?.state.ui).toBe(snapshot.state.ui);
    expect(recovered?.sidebar).toBe(snapshot.sidebar);
  });

  test("publishes a contiguous state-delta burst once", () => {
    setAppStoreSnapshot(makeSnapshot());
    const listener = vi.fn();
    const unsubscribe = useAppStore.subscribe((state) => state.snapshot, listener);
    listener.mockClear();

    const deltas = Array.from({ length: 100 }, (_, index) => ({
      generation: index + 1,
      changed: {
        state: {
          domain: {
            search_crawler: {
              rooms: {},
              last_active: null
            }
          }
        }
      }
    }));

    expect(applyAppStoreDeltas(deltas)).toBe(true);
    expect(useAppStore.getState().stateGeneration).toBe(100);
    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
  });

  test("delta-applied snapshots match equivalent full snapshots", () => {
    const previous = makeSnapshot();
    const next = structuredClone(previous);
    next.state_generation = 1;
    next.state.domain.search_crawler = {
      rooms: {
        "!room-crawler:example.invalid": {
          kind: "running",
          processed: 8,
          indexed: 5
        }
      },
      last_active: {
        room_id: "!room-crawler:example.invalid",
        updated_at_ms: 1_800_000_000_000,
        status: "running",
        processed: 8,
        indexed: 5
      }
    };
    next.state.ui.navigation = {
      ...next.state.ui.navigation,
      active_room_id: "!room-b:example.invalid"
    };

    const delta = {
      generation: 1,
      changed: {
        state: {
          domain: {
            search_crawler: next.state.domain.search_crawler
          },
          ui: {
            navigation: next.state.ui.navigation
          }
        }
      }
    };

    expect(applyDeltaToState(previous, delta)).toEqual(applySnapshotToState(previous, next));
  });

  // #1953: a delta carries no account scope of its own, so it must keep the one
  // the backing snapshot declared. Dropping it made the renderer unable to tell
  // whether a snapshot still belonged to the tab it rendered, which left a
  // deferred notification activation waiting for an unrelated full snapshot.
  test("a delta keeps the account scope the snapshot declared (#1953)", () => {
    const snapshot = makeSnapshot();
    snapshot.account_tab_id = "harness-account-tab";
    setAppStoreSnapshot(snapshot);

    expect(
      applyAppStoreDelta({
        generation: 1,
        changed: {
          state: {
            domain: {
              sync: { reconnecting: "network_offline" }
            }
          }
        }
      })
    ).toBe(true);

    expect(getAppStoreSnapshot()?.account_tab_id).toBe("harness-account-tab");
    expect(getAppStoreSnapshot()?.state.domain.sync).toEqual({
      reconnecting: "network_offline"
    });
  });

  test("ignores stale deltas after a full snapshot reset without applying or refreshing", () => {
    const snapshot = makeSnapshot();
    snapshot.state_generation = 4;
    setAppStoreSnapshot(snapshot);

    expect(useAppStore.getState().stateGeneration).toBe(4);

    // A stale delta (same generation as the just-applied full snapshot) is
    // already reflected. It must be ignored as handled (no refresh) AND must
    // not clobber the reset state with its trailing payload.
    expect(
      applyAppStoreDelta({
        generation: 4,
        changed: {
          state: {
            ui: {
              navigation: {
                active_space_id: null,
                active_room_id: "!stale-room:example.invalid",
                home_selection: { kind: "activity" },
                space_local_presentations: {},
                legacy_frontend_preferences_imported: false,
                event_navigation: { kind: "idle" },
                last_room_by_space_id: {}
              }
            }
          }
        }
      })
    ).toBe(true);
    expect(useAppStore.getState().stateGeneration).toBe(4);
    expect(getAppStoreSnapshot()?.state.ui.navigation.active_room_id).toBe(
      "!room-alpha:example.invalid"
    );

    // The next contiguous delta still applies.
    expect(
      applyAppStoreDelta({
        generation: 5,
        changed: { state: { domain: { search_crawler: { rooms: {}, last_active: null } } } }
      })
    ).toBe(true);
    expect(useAppStore.getState().stateGeneration).toBe(5);
  });

  test("rejects stale full snapshots after a newer state delta has applied", () => {
    const initial = makeSnapshot();
    initial.state_generation = 4;
    initial.state.ui.navigation.active_space_id = "!space-alpha:example.invalid";
    initial.state.ui.navigation.active_room_id = "!room-alpha:example.invalid";
    setAppStoreSnapshot(initial);

    expect(
      applyAppStoreDelta({
        generation: 5,
        changed: {
          state: {
            ui: {
              navigation: {
                ...initial.state.ui.navigation,
                active_space_id: "!space-beta:example.invalid",
                active_room_id: "!room-beta:example.invalid"
              }
            }
          }
        }
      })
    ).toBe(true);

    const stale = structuredClone(initial);
    stale.state_generation = 4;
    stale.state.ui.navigation.active_space_id = "!space-alpha:example.invalid";
    stale.state.ui.navigation.active_room_id = "!room-alpha:example.invalid";
    setAppStoreSnapshot(stale);

    expect(useAppStore.getState().stateGeneration).toBe(5);
    expect(getAppStoreSnapshot()?.state.ui.navigation.active_space_id).toBe(
      "!space-beta:example.invalid"
    );
    expect(getAppStoreSnapshot()?.state.ui.navigation.active_room_id).toBe(
      "!room-beta:example.invalid"
    );
  });

  test("rejects gapped state deltas so the caller can reset from a full snapshot", () => {
    setAppStoreSnapshot(makeSnapshot());

    expect(
      applyAppStoreDelta({
        generation: 1,
        changed: {
          state: {
            ui: {
              navigation: {
                active_space_id: null,
                active_room_id: "!room-a:example.invalid",
                home_selection: { kind: "activity" },
                space_local_presentations: {},
                legacy_frontend_preferences_imported: false,
                event_navigation: { kind: "idle" },
                last_room_by_space_id: {}
              }
            }
          }
        }
      })
    ).toBe(true);
    expect(
      applyAppStoreDelta({
        generation: 3,
        changed: { state: { domain: { search_crawler: { rooms: {}, last_active: null } } } }
      })
    ).toBe(false);
  });

  test("ignores already-applied deltas without requesting a full refresh", () => {
    const snapshot = makeSnapshot();
    snapshot.state_generation = 10;
    setAppStoreSnapshot(snapshot);

    const staleChange = {
      changed: { state: { domain: { search_crawler: { rooms: {}, last_active: null } } } }
    };

    // A full snapshot (command response or refresh) just landed generation 10.
    // Background StateDeltas emitted at or before generation 10 are already
    // reflected, so they must be ignored as handled (return true) and must NOT
    // ask the caller to refresh. Returning false here is what makes App.tsx
    // call get_snapshot again, which lands a newer generation and turns every
    // trailing delta stale -> a self-amplifying refresh storm at scale.
    expect(applyAppStoreDelta({ generation: 8, ...staleChange })).toBe(true);
    expect(applyAppStoreDelta({ generation: 9, ...staleChange })).toBe(true);
    expect(applyAppStoreDelta({ generation: 10, ...staleChange })).toBe(true);

    // The next contiguous delta still applies normally.
    expect(applyAppStoreDelta({ generation: 11, ...staleChange })).toBe(true);
    expect(useAppStore.getState().stateGeneration).toBe(11);

    // A genuine forward gap still requests a refresh.
    expect(applyAppStoreDelta({ generation: 13, ...staleChange })).toBe(false);
  });

  test("does not storm refreshes when background deltas trail a full snapshot under load", () => {
    // The core has churned far ahead from large-account background sync.
    const CORE_LATEST = 200;
    const base = makeSnapshot();
    base.state_generation = 0;
    setAppStoreSnapshot(base);

    let refreshCount = 0;
    const refresh = () => {
      refreshCount += 1;
      const full = makeSnapshot();
      full.state_generation = CORE_LATEST;
      setAppStoreSnapshot(full);
    };

    // A selectRoom/refresh command response lands the latest generation first.
    refresh();

    // Then the in-flight background deltas (generations 1..CORE_LATEST) arrive,
    // every one now stale relative to the applied full snapshot. App.tsx calls
    // refresh() on each non-applied delta, so the bug produces one full
    // get_snapshot per trailing delta; the fix ignores them.
    for (let generation = 1; generation <= CORE_LATEST; generation += 1) {
      const applied = applyAppStoreDelta({
        generation,
        changed: { state: { domain: { search_crawler: { rooms: {}, last_active: null } } } }
      });
      if (!applied) {
        refresh();
      }
    }

    expect(refreshCount).toBe(1);
  });

  test("counts applied, stale-ignored, and forward-gap deltas for transport diagnostics", () => {
    const snapshot = makeSnapshot();
    snapshot.state_generation = 2;
    setAppStoreSnapshot(snapshot);
    const change = {
      changed: { state: { domain: { search_crawler: { rooms: {}, last_active: null } } } }
    };

    applyAppStoreDelta({ generation: 3, ...change }); // contiguous -> applied
    applyAppStoreDelta({ generation: 2, ...change }); // stale -> ignored, no refresh
    applyAppStoreDelta({ generation: 99, ...change }); // forward gap -> refresh requested

    expect(getAppStoreDeltaStats()).toEqual({
      applied: 1,
      staleIgnored: 1,
      gapRefreshRequested: 1
    });
  });
});

describe("session-scoped optional delta merge", () => {
  test("applies an explicit nested null clear instead of retaining the previous reason", () => {
    const snapshot = makeSnapshot();
    snapshot.state.domain.session_lock_reason = { kind: "unknownToken", soft_logout: true };
    const next = applyDeltaToState(snapshot, {
      generation: 1,
      changed: { state: { domain: { session_lock_reason: null } } }
    });
    expect(next?.state.domain.session_lock_reason).toBeNull();
  });

  test("clears the active-session account-management destination", () => {
    const snapshot = makeSnapshot();
    snapshot.state.domain.account_management_url = "https://account.example/devices";
    const next = applyDeltaToState(snapshot, {
      generation: 1,
      changed: { state: { domain: { account_management_url: null } } }
    });
    expect(next?.state.domain.account_management_url).toBeNull();
  });
});

function makeSnapshot(): DesktopSnapshot {
  return {
    state: {
      schema_version: 8,
      domain: {
        session: { kind: "ready", homeserver: "https://example.invalid", user_id: "@user:example.invalid", device_id: "DEVICE" },
        session_lock_reason: null,
        secure_backup_gate: { kind: "ready" },
        conversation_access: { readable: true, listAuthoritative: true, sendAdmitted: true },
        current_session_status: { status: "idle" },
        device_cleanup: { kind: "idle" },
        auth: { kind: "unknown" },
        settings: {
          values: {
            locale: { language_tag: null, text_direction: "auto" },
            appearance: { theme: "system", density: "comfortable" },
            typography: { font: "system", emoji: "system" },
            keyboard: { composer_send_shortcut: "enter" },
            composer: { math_mode: true, recent_emojis: [] },
            quick_reactions: { reactions: null },
            gif_picker: { enabled: false, provider: "giphy", rating: "pg" },
            notifications: {
              desktop_notifications: true,
              sound: true,
              badges: true,
              message_previews: true,
              send_read_receipts: true,
              send_typing_notifications: true
            },
            delivery: {
              sinks: []
            },
            display: {
              code_block_wrap: true,
              hide_redacted: false,
              show_room_and_member_changes: true,
              url_previews_enabled: true,
              encrypted_url_previews_enabled: false
            },
            window: { close_to_tray: true },
            webview: { clear_memory_cache_hourly: true },
            room_history: { inactive_room_capacity: 20 },
            updates: { auto_check: true, include_prereleases: false },
            mcp: { enabled: true, allowed_senders: { added: [], removed: [] } },
            agent_accounts: { accounts: {} },
            media: {
              image_upload_compression_policy: {
                threshold_bytes: 1048576,
                threshold_long_edge: 2560,
                target_long_edge: 2048,
                quality_percent: 82
              }
            },
            search_crawler: {
              speed: "standard",
              include_media_captions: true,
              include_filenames: true
            },
            thread_list_order: { kind: "latestReply" },
            room_list_sort: { kind: "activity" },
            sidebar: {
              category: "rooms",
              collapsed: { favourites: false, low_priority: false, not_joined: false }
            },
            legacy_frontend_preferences_imported: false
          },
          persistence: { kind: "idle" }
        },
        link_preview_settings: { room_overrides: {} },
        room_preferences: { rooms: {} },
        locale_profile: {
          lang: "en",
          dir: "ltr",
          catalog_locale: "en",
          pseudo_locale: "none",
          platform: "linux",
          modifier_labels: { primary: "Ctrl" }
        },
        typography_profile: {
          font: "system",
          emoji: "system",
          platform: "linux",
          font_asset: "systemFallback",
          emoji_asset: "systemFallback"
        },
        quick_reactions_profile: {
          reactions: ["\u{1F44D}\uFE0F", "\u2705\uFE0F", "\u{1F602}", "\u2764\uFE0F", "\u{1F389}", "\u{1F440}"],
          is_customized: false
        },
        profile: {
          own: { display_name: null, avatar: null },
          users: {
            "@alpha-user:example.invalid": {
              user_id: "@alpha-user:example.invalid",
              display_name: "Alpha User",
              display_label: "Alpha User",
              original_display_label: "Alpha User",
              mention_search_terms: ["alpha", "@alpha-user:example.invalid"],
              avatar: null
            }
          },
          room_users: {},
          local_aliases: {},
          local_alias_update: { kind: "idle" },
          ignored_user_ids: [],
          ignored_user_update: { kind: "idle" },
          update: { kind: "idle" }
        },
        space_children: { selected_space_id: null, generation: 0, children: [], load: { kind: "idle" } },
        space_members: {
          selected_space_id: null,
          generation: 0,
          space_joined: [],
          space_invited: [],
          child_room_only: [],
          child_room_count: 0,
          complete_child_room_count: 0,
          incomplete_child_room_count: 0,
          power_levels_revision: null,
          can_edit_roles: false,
          operation: { kind: "idle" }
        },
        sync: "running",
        spaces: [
          {
            space_id: "!space-alpha:example.invalid",
            raw_name: null,
            display_name: "Alpha Space",
            avatar: null,
            join_rule: null,
            topic: null,
            child_room_ids: ["!room-alpha:example.invalid"],
            parent_side_child_room_ids: ["!room-alpha:example.invalid"]
          }
        ],
        rooms: [
          {
            room_id: "!room-alpha:example.invalid",
            display_name: "Alpha Room",
            display_label: "Alpha Room",
            original_display_label: "Alpha Room",
            avatar: null,
            is_dm: false,
            dm_user_ids: [],
            tags: { favourite: null, low_priority: null },
            unread_count: 0,
            parent_space_ids: ["!space-alpha:example.invalid"],
            dm_space_ids: [],
            is_encrypted: false,
            joined_members: 2
          },
          {
            room_id: "!room-beta:example.invalid",
            display_name: "Beta DM",
            display_label: "Beta User",
            original_display_label: "Beta User",
            avatar: null,
            is_dm: true,
            dm_user_ids: ["@beta-user:example.invalid"],
            tags: { favourite: null, low_priority: null },
            unread_count: 1,
            parent_space_ids: [],
            dm_space_ids: ["!space-alpha:example.invalid"],
            is_encrypted: true
          }
        ],
        invites: [],
        room_interactions: {},
        room_notification_settings: {},
        account_management_url: null,
        account_management: { kind: "idle" },
        account_notifications: {
          load: { kind: "notLoaded" },
          snapshot: null,
          pending_email: null,
          operation: { kind: "idle" }
        },
        saved_messages: {
          load: { kind: "idle" },
          items: [],
          operation: { kind: "idle" },
          pending_mutations: []
        },
        image_packs: {
          load: { kind: "idle" },
          room_packs: {},
          thumbnails: {},
          operation: { kind: "idle" },
          pending_mutations: [],
          resolved: {
            default: { emoticon_sections: [], sticker_sections: [], mxc_lookup: {} },
            by_room: {}
          }
        },
        gif_picker: {
          api_key_configured: false,
          key_mutation: { kind: "idle" },
          search: { kind: "idle" },
          media_cache: {}
        },
        notification_delivery: { sinks: [], presets: [] },
        contact_security: { user_id: null, load: { kind: "idle" }, summary: null, verification_busy: false },
        sender_device_advisories: { rooms: {} },
        account_management_capabilities: { change_password: { kind: "unknown" }, deactivate_account: { kind: "unknown" }, sign_out_other_sessions: { kind: "unknown" } },
        soft_logout_reauth: { kind: "idle" },
        qr_login: { kind: "idle" },
        directory: {
        query: { kind: "closed" },
        preview: { kind: "closed" },
        join: { kind: "idle" },
      },
        room_management: { selected_room_id: null, settings: null, operation: { kind: "idle" } },
        mention_candidates: { targets: [] },
        activity: { kind: "closed" },
        thread_attention: { kind: "closed" },
        search: { kind: "closed" },
        search_crawler: { rooms: {}, last_active: null },
        live_signals: { rooms: {}, presence: {} },
        e2ee_trust: {
          verification: { kind: "idle" },
          cross_signing: { kind: "unknown" },
          key_backup: { kind: "unknown" },
          identity_reset: { kind: "idle" },
          key_management: {
            room_key_export: { kind: "idle" },
            room_key_import: { kind: "idle" },
            secure_backup_setup: { kind: "idle" },
            passphrase_change: { kind: "idle" }
          },
          devices: [],
          unverified_own_sessions_alert: null,
          key_upload: "idle"
        },
        local_encryption: { kind: "unknown" },
        native_attention: {
          summary: {
            unread_count: 0,
            highlight_count: 0,
            badge_count: 0,
            candidate: null,
            capabilities: {
              notifications: "unknown",
              badge: "unknown",
              overlay_icon: "unknown",
              sound: "unknown",
              tray: "unknown",
              activation: "unknown"
            }
          },
          dispatch: { kind: "idle" }
        },
        cjk_text_policy: {
          japanese_catalog: {
            catalog_locale: "en",
            complete: true,
            missing_message_ids: []
          },
          normalization: {
            form: "nfkc",
            width_fold: true,
            kana_fold: true
          },
          collation: {
            locale: "ja",
            numeric: true,
            case_first: null
          }
        }
      },
      ui: {
        navigation: {
          active_space_id: "!space-alpha:example.invalid",
          active_room_id: "!room-alpha:example.invalid",
          home_selection: { kind: "activity" },
          space_local_presentations: {},
          legacy_frontend_preferences_imported: false,
          event_navigation: { kind: "idle" }
        },
        room_list: {
          readiness: { kind: "ready", source: "cache", generation: 0 },
          active_filter: { kind: "rooms" },
          sort: { kind: "activity" },
          items: []
        },
        timeline: {
          room_id: "!room-alpha:example.invalid",
          is_subscribed: true,
          is_paginating_backwards: false,
          composer: { accepted_submission_ids: [], pending_transaction_id: null, draft_revision: COMPOSER_DRAFT_REVISION_ZERO, last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO, draft: "hello", document: { version: 2, inlines: [{ kind: "text", text: "hello" }] }, mode: "Plain" },
          submission_registry: { accepted_submission_ids: [], settled_submission_ids: [] },
          scheduled_send_capability: "unknown",
          scheduled_sends: [],
          staged_uploads: [],
          media_gallery: [],
          media_gallery_pagination: "idle",
          media_downloads: {}, reply_quote_thumbnails: {},
          continuity: { kind: "unknown" }
        },
        thread: {
          kind: "open",
          room_id: "!room-alpha:example.invalid",
          root_event_id: "$thread-root:example.invalid",
          intent: "existingThread",
          is_subscribed: true,
          composer: { accepted_submission_ids: [], pending_transaction_id: null, draft_revision: COMPOSER_DRAFT_REVISION_ZERO, last_accepted_clear_revision: COMPOSER_DRAFT_REVISION_ZERO, draft: "", document: { version: 2, inlines: [] }, mode: "Plain" },
          staged_uploads: []
        },
        focused_context: { kind: "closed" },
        files_view: { kind: "closed" }, history_export: { kind: "idle" },
        threads_list: { kind: "closed" },
        scheduled_sends_list: { kind: "closed" },
        errors: [],
        basic_operation: { kind: "idle" },
        room_address_availability: { kind: "idle" }
      }
    },
    sidebar: {
      active_space_id: "!space-alpha:example.invalid",
      account_home: {
        display_name: "Home",
        unread_count: 0,
        highlight_count: 0,
        invite_count: 0,
        attention_count: 0,
        is_active: true
      },
      space_rail: [
        {
          space_id: "!space-alpha:example.invalid",
          display_name: "Alpha Space",
          avatar: null,
          unread_count: 0,
          highlight_count: 0,
          is_active: true,
          leave_candidates: []
        }
      ],
      space_rooms: [
        {
          room_id: "!room-alpha:example.invalid",
          display_name: "Alpha Room",
          avatar: null,
          tags: { favourite: null, low_priority: null },
          unread_count: 0,
          highlight_count: 0
        }
      ],
      not_joined_space_rooms: [],
      global_dms: [
        {
          room_id: "!room-beta:example.invalid",
          display_name: "Beta User",
          avatar: null,
          tags: { favourite: null, low_priority: null },
          unread_count: 1,
          highlight_count: 0
        }
      ],
      space_unread_count: 0,
      dm_unread_count: 1,
      space_highlight_count: 0,
      dm_highlight_count: 0,
      sections: { favourites: [], rooms: [], people: [], low_priority: [], not_joined: [] }
    },
    timeline: [
      {
        room_id: "!room-alpha:example.invalid",
        event_id: "$event-alpha:example.invalid",
        sender: "@alpha-user:example.invalid",
        timestamp_ms: 1710000000000,
        body: "Hello world",
        attachment_filename: null,
        reply_count: 0
      }
    ],
    thread: {
      room_id: "!room-alpha:example.invalid",
      root_event_id: "$thread-root:example.invalid",
      replies: [
        {
          room_id: "!room-alpha:example.invalid",
          root_event_id: "$thread-root:example.invalid",
          event_id: "$thread-reply:example.invalid",
          sender: "@alpha-user:example.invalid",
          timestamp_ms: 1710000001000,
          body: "Reply"
        }
      ]
    }
  } as DesktopSnapshot;
}
