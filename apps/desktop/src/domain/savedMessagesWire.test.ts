import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";

const goldenSnapshot: {
  state: {
    domain: Record<string, unknown>;
  };
} = JSON.parse(
  readFileSync(
    new URL("../../src-tauri/tests/golden/frontend_app_state.json", import.meta.url),
    "utf8"
  )
);

const goldenCoreEvents: Record<string, unknown> = JSON.parse(
  readFileSync(new URL("./coreEvents.generated.json", import.meta.url), "utf8")
);

describe("saved_messages wire contract (#60)", () => {
  test("frontend_app_state golden snapshot carries populated domain.saved_messages", () => {
    const saved = goldenSnapshot.state.domain.saved_messages as
      | Record<string, unknown>
      | undefined;
    expect(saved).toBeDefined();
    expect(Object.keys(saved!).sort()).toEqual([
      "items",
      "load",
      "operation",
      "pending_mutations"
    ]);
    expect(Array.isArray(saved!.items)).toBe(true);
    expect((saved!.items as unknown[]).length).toBeGreaterThanOrEqual(2);
  });

  test("coreEvents golden artifact carries SavedMessagesUpdated and SavedMessagesOperationFailed", () => {
    expect(goldenCoreEvents.account_saved_messages_updated).toBeDefined();
    expect(goldenCoreEvents.operation_failed_saved_messages).toBeDefined();
  });
});
