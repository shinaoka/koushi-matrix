import { describe, expect, test } from "vitest";

import type { ImagePacksState } from "../domain/types";
import { collectCustomPackSections, findCustomEmojiByMxc } from "./CustomEmojiImage";

function emptyUsagePackState(): ImagePacksState {
  // Mirrors Rust `resolve_image_packs_view` on an imported MSC2545 pack with
  // empty pack-level and image-level `usage`: Rust defaults effective usage to
  // `["emoticon"]` only, so `sticker_sections` stays empty.
  return {
    load: { kind: "loaded" },
    account_pack: {
      scope: { kind: "account" },
      pack: {
        display_name: "Imported Empty Usage Pack"
      },
      images: {
        bare_emoji: {
          url: "mxc://example.invalid/bare-emoji",
          body: "Bare emoji"
        }
      }
    },
    room_packs: {
      "!room-a:example.invalid": [
        {
          scope: {
            kind: "room",
            room_id: "!room-a:example.invalid",
            state_key: "room-a"
          },
          pack: {
            display_name: "Room A Pack"
          },
          images: {
            room_override: {
              url: "mxc://example.invalid/bare-emoji",
              body: "Room A override"
            }
          }
        }
      ]
    },
    thumbnails: {},
    operation: { kind: "idle" },
    pending_mutations: [],
    resolved: {
      default: {
        emoticon_sections: [
          {
            id: "account",
            scope: { kind: "account" },
            display_name: "Imported Empty Usage Pack",
            items: [
              {
                shortcode: "bare_emoji",
                body: "Bare emoji",
                url: "mxc://example.invalid/bare-emoji",
                effective_usage: ["emoticon"]
              }
            ]
          }
        ],
        sticker_sections: [],
        mxc_lookup: {
          "mxc://example.invalid/bare-emoji": {
            shortcode: "bare_emoji",
            body: "Bare emoji"
          }
        }
      },
      by_room: {
        "!room-a:example.invalid": {
          emoticon_sections: [
            {
              id: "room:!room-a:example.invalid:room-a",
              scope: {
                kind: "room",
                room_id: "!room-a:example.invalid",
                state_key: "room-a"
              },
              display_name: "Room A Pack",
              items: [
                {
                  shortcode: "room_override",
                  body: "Room A override",
                  url: "mxc://example.invalid/bare-emoji",
                  effective_usage: ["emoticon"]
                }
              ]
            },
            {
              id: "account",
              scope: { kind: "account" },
              display_name: "Imported Empty Usage Pack",
              items: [
                {
                  shortcode: "bare_emoji",
                  body: "Bare emoji",
                  url: "mxc://example.invalid/bare-emoji",
                  effective_usage: ["emoticon"]
                }
              ]
            }
          ],
          sticker_sections: [],
          mxc_lookup: {
            "mxc://example.invalid/bare-emoji": {
              shortcode: "room_override",
              body: "Room A override"
            }
          }
        }
      }
    }
  };
}

describe("CustomEmojiImage Rust-resolved projection consumer (#52)", () => {
  test("empty-usage pack appears in emoticon picker only and not in sticker picker", () => {
    const state = emptyUsagePackState();

    const defaultEmoticons = collectCustomPackSections(state, "emoticon", null);
    const defaultStickers = collectCustomPackSections(state, "sticker", null);
    expect(defaultEmoticons).toHaveLength(1);
    expect(defaultEmoticons[0].items.map((item) => item.shortcode)).toEqual(["bare_emoji"]);
    expect(defaultStickers).toEqual([]);

    const roomEmoticons = collectCustomPackSections(
      state,
      "emoticon",
      "!room-a:example.invalid"
    );
    const roomStickers = collectCustomPackSections(
      state,
      "sticker",
      "!room-a:example.invalid"
    );
    expect(roomEmoticons.map((section) => section.id)).toEqual([
      "room:!room-a:example.invalid:room-a",
      "account"
    ]);
    expect(roomStickers).toEqual([]);
  });

  test("findCustomEmojiByMxc consumes Rust-resolved room and default lookup maps", () => {
    const state = emptyUsagePackState();

    expect(
      findCustomEmojiByMxc(
        state,
        "mxc://example.invalid/bare-emoji",
        "!room-a:example.invalid"
      )
    ).toEqual({
      shortcode: "room_override",
      body: "Room A override"
    });

    // Rooms without entries in `by_room` read `resolved.default`.
    expect(
      findCustomEmojiByMxc(
        state,
        "mxc://example.invalid/bare-emoji",
        "!room-without-packs:example.invalid"
      )
    ).toEqual({
      shortcode: "bare_emoji",
      body: "Bare emoji"
    });
  });
});
