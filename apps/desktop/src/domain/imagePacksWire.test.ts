import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type { CoreEventPayload } from "./coreEvents";
import type { AppDomainState } from "./types";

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
      ]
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
});
