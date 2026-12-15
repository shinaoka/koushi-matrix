// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import { useAppStore } from "../../domain/appStore";
import type { TimelineItem } from "../../domain/coreEvents";
import type { DesktopSnapshot, ImagePackUsage } from "../../domain/types";
import { defaultSnapshotResponse } from "../../test/tauriIpcMock";
import { message } from "../timelineViewTestSupport";
import { TimelineItemRow } from "./TimelineItemRow";

afterEach(() => {
  cleanup();
  useAppStore.setState({ snapshot: null, stateGeneration: null });
});

beforeAll(async () => {
  // Warm the lazily imported picker chunk so the interaction assertions do not
  // race the first module load.
  await import("../EmojiPicker");
});

// Rust resolves `:party:` to this pack image's `mxc://` URI before sending.
const PARTY_MXC = "mxc://example.invalid/party";

function seedEmoticonPack() {
  const snapshot = defaultSnapshotResponse() as unknown as DesktopSnapshot;
  const item = {
    shortcode: "party",
    body: "Party",
    url: PARTY_MXC,
    info: { mimetype: "image/png", w: 128, h: 128 },
    effective_usage: ["emoticon"] as ImagePackUsage[]
  };
  snapshot.state.domain.image_packs = {
    load: { kind: "loaded" },
    account_pack: {
      scope: { kind: "account" },
      pack: { display_name: "Synthetic Pack", usage: ["emoticon"] },
      images: {
        party: {
          url: PARTY_MXC,
          body: "Party",
          info: { mimetype: "image/png", w: 128, h: 128 },
          usage: ["emoticon"]
        }
      }
    },
    room_packs: {},
    thumbnails: {},
    operation: { kind: "idle" },
    pending_mutations: [],
    resolved: {
      default: {
        emoticon_sections: [
          {
            id: "account",
            scope: { kind: "account" },
            display_name: "Synthetic Pack",
            items: [item]
          }
        ],
        sticker_sections: [],
        mxc_lookup: {
          [PARTY_MXC]: { shortcode: "party", body: "Party" }
        }
      },
      by_room: {}
    }
  };
  useAppStore.setState({ snapshot, stateGeneration: 1 });
}

function renderRow(
  item: TimelineItem,
  handlers: {
    onSendReaction?: (roomId: string, eventId: string, reactionKey: string) => void;
    onRedactReaction?: (
      roomId: string,
      eventId: string,
      reactionKey: string,
      reactionEventId: string
    ) => void;
  } = {}
) {
  const onSendReaction = handlers.onSendReaction ?? vi.fn();
  const onRedactReaction = handlers.onRedactReaction ?? vi.fn();
  const view = render(
    <TimelineItemRow
      item={item}
      roomId="!room:example.invalid"
      onReply={vi.fn()}
      onOpenThread={vi.fn()}
      onSendReaction={onSendReaction}
      onRedactReaction={onRedactReaction}
      onEdit={vi.fn()}
      onRedact={vi.fn()}
    />
  );
  return { ...view, onSendReaction, onRedactReaction };
}

async function selectParty() {
  fireEvent.click(screen.getByRole("button", { name: "Add reaction" }));
  fireEvent.click(screen.getByRole("button", { name: "More reactions" }));
  const picker = await screen.findByRole("dialog", { name: "Emoji" });
  fireEvent.click(await within(picker).findByRole("button", { name: ":party:" }));
}

describe("custom emoji reactions (#2481)", () => {
  it(
    "sends the resolved mxc key when selecting a custom emoji from the picker",
    async () => {
      seedEmoticonPack();
      const { onSendReaction, onRedactReaction } = renderRow(message("$react", "React here"));

      await selectParty();

      await waitFor(() => {
        expect(onSendReaction).toHaveBeenCalledWith(
          "!room:example.invalid",
          "$react",
          PARTY_MXC
        );
      });
      expect(onRedactReaction).not.toHaveBeenCalled();
    },
    20_000
  );

  it(
    "redacts instead of sending a duplicate when the same custom emoji is selected twice",
    async () => {
      seedEmoticonPack();
      const base = message("$react", "React here");
      const onSendReaction = vi.fn();
      const onRedactReaction = vi.fn();
      const { rerender } = renderRow(base, { onSendReaction, onRedactReaction });

      await selectParty();
      await waitFor(() => {
        expect(onSendReaction).toHaveBeenCalledWith(
          "!room:example.invalid",
          "$react",
          PARTY_MXC
        );
      });

      rerender(
        <TimelineItemRow
          item={{
            ...base,
            reactions: [
              {
                key: PARTY_MXC,
                count: 1,
                reacted_by_me: true,
                my_reaction_event_id: "$reaction:example.invalid",
                sender_preview: []
              }
            ]
          }}
          roomId="!room:example.invalid"
          onReply={vi.fn()}
          onOpenThread={vi.fn()}
          onSendReaction={onSendReaction}
          onRedactReaction={onRedactReaction}
          onEdit={vi.fn()}
          onRedact={vi.fn()}
        />
      );

      await selectParty();

      await waitFor(() => {
        expect(onRedactReaction).toHaveBeenCalledWith(
          "!room:example.invalid",
          "$react",
          PARTY_MXC,
          "$reaction:example.invalid"
        );
      });
      expect(onSendReaction).toHaveBeenCalledTimes(1);
    },
    20_000
  );

  it("keeps toggling a reaction pill through its own key", () => {
    const item: TimelineItem = {
      ...message("$react", "React here"),
      reactions: [
        {
          key: "👍",
          count: 1,
          reacted_by_me: true,
          my_reaction_event_id: "$reaction:example.invalid",
          sender_preview: []
        }
      ]
    };
    const { onSendReaction, onRedactReaction } = renderRow(item);

    fireEvent.click(screen.getByRole("button", { name: "Reaction 👍, count 1" }));

    expect(onRedactReaction).toHaveBeenCalledWith(
      "!room:example.invalid",
      "$react",
      "👍",
      "$reaction:example.invalid"
    );
    expect(onSendReaction).not.toHaveBeenCalled();
  });
});
