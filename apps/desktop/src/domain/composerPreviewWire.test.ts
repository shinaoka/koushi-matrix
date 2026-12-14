import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";

import type { ComposerPreview } from "./coreEvents";

/**
 * #2341: `composerPreview.generated.json` is written from the Rust
 * serialization of `ComposerPreview` (see `composer_preview_wire_tests.rs` in
 * src-tauri). Each literal below is typed by the hand-kept mirror, so a key the
 * mirror renames is a type error here, and a key Rust renames makes the
 * comparison fail.
 */
const golden: Record<"message" | "empty" | "notPreviewable", unknown> = JSON.parse(
  readFileSync(new URL("./composerPreview.generated.json", import.meta.url), "utf8")
);

describe("ComposerPreview wire contract", () => {
  test("the message mirror reads the keys Rust writes", () => {
    const mirror: ComposerPreview = {
      kind: "message",
      body: "synthetic body",
      message_kind: "emote",
      sender_label: "Member 1",
      spoiler_spans: [{ start_utf16: 0, end_utf16: 9, reason: "synthetic reason" }],
      formatted: {
        html: "<em>synthetic</em> body",
        plain_text: "synthetic body",
        code_blocks: [{ language: "rust", body: "fn main() {}" }]
      },
      link_ranges: [{ url: "https://example.invalid/", start_utf16: 10, end_utf16: 14 }],
      mentioned_user_ids: ["@member1:example.invalid"],
      mentions_room: true
    };
    expect(golden.message).toEqual(mirror);
  });

  test("the empty and not-previewable answers carry only their kind", () => {
    const empty: ComposerPreview = { kind: "empty" };
    const notPreviewable: ComposerPreview = { kind: "notPreviewable" };
    expect(golden.empty).toEqual(empty);
    expect(golden.notPreviewable).toEqual(notPreviewable);
  });
});
