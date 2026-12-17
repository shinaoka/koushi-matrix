import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type { AppDomainState, SettingsValues } from "./types";

const golden: {
  state: {
    domain: {
      quick_reactions_profile: Record<string, unknown>;
      settings: { values: { quick_reactions: Record<string, unknown> } };
    };
  };
} = JSON.parse(
  readFileSync(
    new URL("../../src-tauri/tests/golden/frontend_app_state.json", import.meta.url),
    "utf8"
  )
);

describe("quick_reactions wire contract (#2013)", () => {
  test("QuickReactionsProfile TypeScript mirror matches Rust-serialized golden snapshot", () => {
    const mirror: AppDomainState["quick_reactions_profile"] = {
      reactions: ["\u{1F44D}\uFE0F", "LGTM"],
      is_customized: true
    };
    expect(Object.keys(mirror).sort()).toEqual(
      Object.keys(golden.state.domain.quick_reactions_profile).sort()
    );
    expect(golden.state.domain.quick_reactions_profile).toEqual(mirror);
  });

  test("QuickReactionsSettings TypeScript mirror matches Rust-serialized golden snapshot", () => {
    const mirror: SettingsValues["quick_reactions"] = {
      reactions: ["\u{1F44D}\uFE0F", "LGTM"]
    };
    expect(Object.keys(mirror).sort()).toEqual(
      Object.keys(golden.state.domain.settings.values.quick_reactions).sort()
    );
    expect(golden.state.domain.settings.values.quick_reactions).toEqual(mirror);
  });
});
