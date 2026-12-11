import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type { CoreEventPayload } from "./coreEvents";
import type { AppDomainState, ImagePacksFailureKind, ResolvedCustomEmoji } from "./types";

const goldenSnapshot: {
  state: {
    domain: {
      image_packs: Record<string, unknown>;
    };
  };
} = JSON.parse(
  readFileSync(
    new URL("../../src-tauri/tests/golden/frontend_app_state.json", import.meta.url),
    "utf8"
  )
);

const goldenCoreEvents: {
  accountImagePacksUpdated: Record<string, unknown>;
  accountImagePackExported: Record<string, unknown>;
  operationFailedImagePacks: Record<string, unknown>;
} = JSON.parse(
  readFileSync(new URL("./coreEvents.generated.json", import.meta.url), "utf8")
);

describe("image_packs wire contract (#52)", () => {
  test("ImagePacksState TypeScript mirror matches Rust-serialized golden snapshot", () => {
    const mirror: AppDomainState["image_packs"] = {
      load: { kind: "loaded" },
      account_pack: {
        scope: { kind: "account" },
        pack: {
          display_name: "Fixture Personal Pack",
          avatar_url: "mxc://example.invalid/pack-avatar",
          attribution: "Fixture Attribution",
          usage: ["emoticon", "sticker"]
        },
        images: {
          wave: {
            url: "mxc://example.invalid/wave",
            body: "Friendly wave",
            info: {
              mimetype: "image/png",
              w: 128,
              h: 128,
              size: 2048
            },
            usage: ["emoticon", "sticker"]
          }
        }
      },
      room_packs: {
        "!room:example.invalid": [
          {
            scope: {
              kind: "room",
              room_id: "!room:example.invalid",
              state_key: "fixture-pack"
            },
            pack: {
              display_name: "Fixture Room Pack",
              usage: ["emoticon"]
            },
            images: {
              party: {
                url: "mxc://example.invalid/party",
                body: "Party icon"
              }
            }
          }
        ]
      },
      thumbnails: {
        "mxc://example.invalid/wave": {
          kind: "ready",
          source_ref: "image-pack/0123456789abcdef",
          width: 128,
          height: 128,
          mime_type: "image/png"
        }
      },
      operation: {
        kind: "working",
        request_id: 95,
        operation: "addImage"
      },
      pending_mutations: [
        {
          request_id: 95,
          operation: "addImage"
        }
      ],
      resolved: {
        default: {
          emoticon_sections: [
            {
              id: "account",
              scope: { kind: "account" },
              display_name: "Fixture Personal Pack",
              items: [
                {
                  shortcode: "wave",
                  body: "Friendly wave",
                  url: "mxc://example.invalid/wave",
                  info: {
                    mimetype: "image/png",
                    w: 128,
                    h: 128,
                    size: 2048
                  },
                  effective_usage: ["emoticon", "sticker"]
                }
              ]
            }
          ],
          sticker_sections: [
            {
              id: "account",
              scope: { kind: "account" },
              display_name: "Fixture Personal Pack",
              items: [
                {
                  shortcode: "wave",
                  body: "Friendly wave",
                  url: "mxc://example.invalid/wave",
                  info: {
                    mimetype: "image/png",
                    w: 128,
                    h: 128,
                    size: 2048
                  },
                  effective_usage: ["emoticon", "sticker"]
                }
              ]
            }
          ],
          mxc_lookup: {
            "mxc://example.invalid/party": {
              shortcode: "party",
              body: "Party icon"
            },
            "mxc://example.invalid/wave": {
              shortcode: "wave",
              body: "Friendly wave"
            }
          }
        },
        by_room: {
          "!room:example.invalid": {
            emoticon_sections: [
              {
                id: "room:!room:example.invalid:fixture-pack",
                scope: {
                  kind: "room",
                  room_id: "!room:example.invalid",
                  state_key: "fixture-pack"
                },
                display_name: "Fixture Room Pack",
                items: [
                  {
                    shortcode: "party",
                    body: "Party icon",
                    url: "mxc://example.invalid/party",
                    effective_usage: ["emoticon"]
                  }
                ]
              },
              {
                id: "account",
                scope: { kind: "account" },
                display_name: "Fixture Personal Pack",
                items: [
                  {
                    shortcode: "wave",
                    body: "Friendly wave",
                    url: "mxc://example.invalid/wave",
                    info: {
                      mimetype: "image/png",
                      w: 128,
                      h: 128,
                      size: 2048
                    },
                    effective_usage: ["emoticon", "sticker"]
                  }
                ]
              }
            ],
            sticker_sections: [
              {
                id: "account",
                scope: { kind: "account" },
                display_name: "Fixture Personal Pack",
                items: [
                  {
                    shortcode: "wave",
                    body: "Friendly wave",
                    url: "mxc://example.invalid/wave",
                    info: {
                      mimetype: "image/png",
                      w: 128,
                      h: 128,
                      size: 2048
                    },
                    effective_usage: ["emoticon", "sticker"]
                  }
                ]
              }
            ],
            mxc_lookup: {
              "mxc://example.invalid/party": {
                shortcode: "party",
                body: "Party icon"
              },
              "mxc://example.invalid/wave": {
                shortcode: "wave",
                body: "Friendly wave"
              }
            }
          }
        }
      }
    };

    expect(Object.keys(mirror).sort()).toEqual(
      Object.keys(goldenSnapshot.state.domain.image_packs).sort()
    );
    expect(goldenSnapshot.state.domain.image_packs).toEqual(mirror);
  });

  test("CoreEvent TypeScript mirror matches Rust-serialized image_packs events", () => {
    const updatedMirror: CoreEventPayload = {
      kind: "Account",
      event: {
        ImagePacksUpdated: {
          request_id: { connection_id: 3, sequence: 7 },
          account_key: "@u:example.test",
          account_pack: {
            scope: { kind: "account" },
            pack: {
              display_name: "Fixture Pack",
              usage: ["emoticon"]
            },
            images: {
              wave: {
                url: "mxc://example.invalid/wave",
                body: "Wave",
                usage: ["emoticon", "sticker"]
              }
            }
          },
          room_packs: {}
        }
      }
    };
    const exportedMirror: CoreEventPayload = {
      kind: "Account",
      event: {
        ImagePackExported: {
          request_id: { connection_id: 3, sequence: 7 },
          account_key: "@u:example.test",
          scope: { kind: "account" },
          json: "{\"images\":{},\"pack\":{}}"
        }
      }
    };
    const failedMirror: CoreEventPayload = {
      kind: "OperationFailed",
      request_id: { connection_id: 3, sequence: 7 },
      failure: {
        ImagePacksOperationFailed: {
          kind: "invalidShortcode"
        }
      }
    };

    expect(goldenCoreEvents.accountImagePacksUpdated).toEqual(updatedMirror);
    expect(goldenCoreEvents.accountImagePackExported).toEqual(exportedMirror);
    expect(goldenCoreEvents.operationFailedImagePacks).toEqual(failedMirror);
  });

  test("ImagePacksFailureKind and ResolvedCustomEmoji match Rust serde wire names", () => {
    const allFailureKinds: Record<ImagePacksFailureKind, true> = {
      sessionRequired: true,
      invalidRoomId: true,
      invalidShortcode: true,
      invalidMxcUri: true,
      invalidImportJson: true,
      packNotFound: true,
      packAlreadyExists: true,
      imageNotFound: true,
      shortcodeAlreadyExists: true,
      invalidImage: true,
      forbidden: true,
      network: true,
      server: true,
      sdk: true
    };
    expect(Object.keys(allFailureKinds).sort()).toEqual([
      "forbidden",
      "imageNotFound",
      "invalidImage",
      "invalidImportJson",
      "invalidMxcUri",
      "invalidRoomId",
      "invalidShortcode",
      "network",
      "packAlreadyExists",
      "packNotFound",
      "sdk",
      "server",
      "sessionRequired",
      "shortcodeAlreadyExists"
    ]);

    const resolvedEmoji: ResolvedCustomEmoji = {
      shortcode: "wave",
      url: "mxc://example.invalid/wave",
      body: "Wave",
      pack_scope: { kind: "account" }
    };
    expect(Object.keys(resolvedEmoji).sort()).toEqual([
      "body",
      "pack_scope",
      "shortcode",
      "url"
    ]);
  });
});
