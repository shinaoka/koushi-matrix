import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";

import type { TimelineRemoteGif } from "../domain/coreEvents";
import {
  SNAPSHOT_SCHEMA_VERSION,
  type AppDomainState,
  type SettingsValues
} from "../domain/types";

const goldenSnapshot = JSON.parse(
  readFileSync(
    new URL("../../src-tauri/tests/golden/frontend_app_state.json", import.meta.url),
    "utf8"
  )
) as {
  state: {
    schema_version: number;
    domain: {
      gif_picker: Record<string, unknown>;
      settings: { values: { gif_picker: Record<string, unknown> } };
    };
  };
};

const coreEventsContract = JSON.parse(
  readFileSync(new URL("./coreEvents.generated.json", import.meta.url), "utf8")
) as Record<string, unknown>;

describe("gif_picker wire contract (#2202)", () => {
  test("schema version matches golden snapshot and domain.gif_picker mirrors Rust DTO", () => {
    expect(goldenSnapshot.state.schema_version).toBe(SNAPSHOT_SCHEMA_VERSION);

    const mirror: AppDomainState["gif_picker"] = {
      api_key_configured: true,
      key_mutation: { kind: "idle" },
      search: {
        kind: "ready",
        request_id: 96,
        query_kind: "search",
        results: [
          {
            id: "fixture-gif-1",
            title: "Fixture Celebration",
            preview_url: "https://media.giphy.com/media/fixture123/200w.gif",
            media_url: "https://media.giphy.com/media/fixture123/giphy.gif",
            width: 320,
            height: 240,
            preview_width: 200,
            preview_height: 150
          }
        ],
        has_more: false,
        next_offset: 1
      },
      media_cache: {
        "https://media.giphy.com/media/fixture123/giphy.gif": {
          kind: "ready",
          source_ref: "gif-remote/0123456789abcdef",
          width: 320,
          height: 240,
          byte_count: 4096
        }
      }
    };

    expect(Object.keys(goldenSnapshot.state.domain.gif_picker).sort()).toEqual(
      Object.keys(mirror).sort()
    );
    expect(goldenSnapshot.state.domain.gif_picker).toEqual(mirror);

    // No raw API key field may ever appear in the frontend snapshot.
    const serialized = JSON.stringify(goldenSnapshot.state.domain.gif_picker);
    expect(serialized).not.toContain("api_key\":");
  });

  test("settings.values.gif_picker mirrors Rust DTO", () => {
    const mirror: SettingsValues["gif_picker"] = {
      enabled: true,
      provider: "giphy",
      rating: "pg"
    };
    expect(Object.keys(goldenSnapshot.state.domain.settings.values.gif_picker).sort()).toEqual(
      Object.keys(mirror).sort()
    );
    expect(goldenSnapshot.state.domain.settings.values.gif_picker).toEqual(mirror);
  });

  test("CoreEvent TimelineItem.remote_gifs matches Rust-serialized contract artifact", () => {
    const raw = JSON.stringify(coreEventsContract);
    expect(raw).toContain("remote_gifs");
    const expected: TimelineRemoteGif = {
      url: "https://media.giphy.com/media/fixture123/giphy.gif",
      provider: "giphy",
      standalone: false
    };
    expect(raw).toContain(JSON.stringify(expected.url));
    expect(raw).toContain(`"provider":"${expected.provider}"`);
  });
});
