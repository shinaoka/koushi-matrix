import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type { CoreEventPayload } from "./coreEvents";
import type { AppDomainState } from "./types";

const goldenSnapshot: {
  state: {
    domain: {
      saved_messages: Record<string, unknown>;
    };
  };
} = JSON.parse(
  readFileSync(
    new URL("../../src-tauri/tests/golden/frontend_app_state.json", import.meta.url),
    "utf8"
  )
);

const goldenCoreEvents: {
  accountSavedMessagesUpdated: Record<string, unknown>;
  operationFailedSavedMessages: Record<string, unknown>;
} = JSON.parse(
  readFileSync(new URL("./coreEvents.generated.json", import.meta.url), "utf8")
);

describe("saved_messages wire contract (#60)", () => {
  test("SavedMessagesState TypeScript mirror matches Rust-serialized golden snapshot", () => {
    const mirror: AppDomainState["saved_messages"] = {
      load: { kind: "loaded" },
      items: [
        {
          room_id: "!room-a:example.invalid",
          event_id: "$saved-newer:example.invalid",
          ts: 1_760_000_120_000
        },
        {
          room_id: "!room-b:example.invalid",
          event_id: "$saved-older:example.invalid",
          ts: 1_760_000_000_000
        }
      ],
      operation: {
        kind: "working",
        request_id: 92,
        operation: "save"
      },
      pending_mutations: [
        {
          request_id: 92,
          operation: "save"
        }
      ]
    };

    expect(Object.keys(mirror).sort()).toEqual(
      Object.keys(goldenSnapshot.state.domain.saved_messages).sort()
    );
    expect(goldenSnapshot.state.domain.saved_messages).toEqual(mirror);
  });

  test("CoreEvent TypeScript mirror matches Rust-serialized saved_messages events", () => {
    const updatedMirror: CoreEventPayload = {
      kind: "Account",
      event: {
        SavedMessagesUpdated: {
          request_id: { connection_id: 3, sequence: 7 },
          account_key: "@u:example.test",
          items: [
            {
              room_id: "!room:example.invalid",
              event_id: "$saved-1:example.invalid",
              ts: 1_760_000_000_000
            }
          ]
        }
      }
    };
    const failedMirror: CoreEventPayload = {
      kind: "OperationFailed",
      request_id: { connection_id: 3, sequence: 7 },
      failure: {
        SavedMessagesOperationFailed: {
          kind: "notSaved"
        }
      }
    };

    expect(goldenCoreEvents.accountSavedMessagesUpdated).toEqual(updatedMirror);
    expect(goldenCoreEvents.operationFailedSavedMessages).toEqual(failedMirror);
  });
});
