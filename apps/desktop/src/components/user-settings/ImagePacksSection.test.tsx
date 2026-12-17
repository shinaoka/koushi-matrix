// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import type { ImagePacksState } from "../../domain/types";
import { ImagePacksSection } from "./ImagePacksSection";
import { t } from "../../i18n/messages";
import {
  withRejectingClipboard
} from "../../test/clipboardRejection";

afterEach(cleanup);

function populatedState(): ImagePacksState {
  return {
    load: { kind: "loaded" },
    account_pack: {
      scope: { kind: "account" },
      pack: {
        display_name: "My Pack",
        usage: ["emoticon", "sticker"]
      },
      images: {
        wave: {
          url: "mxc://example.invalid/wave",
          body: "Friendly wave",
          usage: ["emoticon", "sticker"]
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
            display_name: "My Pack",
            items: [
              {
                shortcode: "wave",
                body: "Friendly wave",
                url: "mxc://example.invalid/wave",
                effective_usage: ["emoticon", "sticker"]
              }
            ]
          }
        ],
        sticker_sections: [
          {
            id: "account",
            scope: { kind: "account" },
            display_name: "My Pack",
            items: [
              {
                shortcode: "wave",
                body: "Friendly wave",
                url: "mxc://example.invalid/wave",
                effective_usage: ["emoticon", "sticker"]
              }
            ]
          }
        ],
        mxc_lookup: {
          "mxc://example.invalid/wave": {
            shortcode: "wave",
            body: "Friendly wave"
          }
        }
      },
      by_room: {}
    }
  };
}

describe("ImagePacksSection (#52)", () => {
  test("dispatches create, add image, rename shortcode, export, import, and delete commands", () => {
    const onRefresh = vi.fn();
    const onLoadRoomPacks = vi.fn();
    const onCreatePack = vi.fn();
    const onDeletePack = vi.fn();
    const onAddImage = vi.fn();
    const onRemoveImage = vi.fn();
    const onSetShortcode = vi.fn();
    const onImportPack = vi.fn();
    const onExportPack = vi.fn();

    render(
      <ImagePacksSection
        imagePacks={populatedState()}
        rooms={[]}
        exportedPack={{
          scope: { kind: "account" },
          json: '{"pack":{"display_name":"My Pack"},"images":{}}'
        }}
        onRefresh={onRefresh}
        onLoadRoomPacks={onLoadRoomPacks}
        onCreatePack={onCreatePack}
        onDeletePack={onDeletePack}
        onAddImage={onAddImage}
        onRemoveImage={onRemoveImage}
        onSetShortcode={onSetShortcode}
        onImportPack={onImportPack}
        onExportPack={onExportPack}
      />
    );

    // Create pack
    fireEvent.change(screen.getByLabelText("Pack name"), {
      target: { value: "New Pack" }
    });
    fireEvent.click(screen.getByRole("button", { name: "Create pack" }));
    expect(onCreatePack).toHaveBeenCalledWith(
      { kind: "account" },
      "New Pack",
      null,
      ["emoticon", "sticker"]
    );

    // Add image via MXC URI
    fireEvent.change(screen.getByLabelText("Shortcode"), {
      target: { value: "spark" }
    });
    fireEvent.change(screen.getByLabelText("Or MXC URI"), {
      target: { value: "mxc://example.invalid/spark" }
    });
    fireEvent.click(screen.getByRole("button", { name: "Add image" }));
    expect(onAddImage).toHaveBeenCalledWith(
      { kind: "account" },
      "spark",
      null,
      ["emoticon", "sticker"],
      { kind: "mxc", url: "mxc://example.invalid/spark" }
    );

    // Rename shortcode
    fireEvent.change(screen.getByLabelText("New shortcode (wave)"), {
      target: { value: "hello" }
    });
    fireEvent.click(screen.getByRole("button", { name: "Rename" }));
    expect(onSetShortcode).toHaveBeenCalledWith({ kind: "account" }, "wave", "hello");

    // Export pack + verify exported JSON is shown
    fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
    expect(onExportPack).toHaveBeenCalledWith({ kind: "account" });
    expect(screen.getByText('{"pack":{"display_name":"My Pack"},"images":{}}')).toBeTruthy();

    // Import pack
    fireEvent.change(screen.getByLabelText("Pack JSON"), {
      target: { value: '{"pack":{},"images":{}}' }
    });
    fireEvent.click(screen.getByRole("button", { name: "Import pack" }));
    expect(onImportPack).toHaveBeenCalledWith(
      { kind: "account" },
      '{"pack":{},"images":{}}',
      false
    );

    // Delete pack
    fireEvent.click(screen.getByRole("button", { name: "Delete pack" }));
    expect(onDeletePack).toHaveBeenCalledWith({ kind: "account" });
  });

  test("renders localized errors for invalidImportJson, shortcodeAlreadyExists, and packAlreadyExists", () => {
    const cases: Array<[ImagePacksState["operation"], string]> = [
      [
        {
          kind: "failed",
          request_id: 1,
          operation: "importPack",
          failure_kind: "invalidImportJson"
        },
        "Invalid MSC2545 pack JSON."
      ],
      [
        {
          kind: "failed",
          request_id: 2,
          operation: "setShortcode",
          failure_kind: "shortcodeAlreadyExists"
        },
        "That shortcode already exists in this pack."
      ],
      [
        {
          kind: "failed",
          request_id: 3,
          operation: "createPack",
          failure_kind: "packAlreadyExists"
        },
        "An image pack already exists for this scope."
      ]
    ];

    for (const [operation, expectedText] of cases) {
      cleanup();
      render(
        <ImagePacksSection
          imagePacks={{ ...populatedState(), operation }}
          rooms={[]}
          exportedPack={null}
          onRefresh={vi.fn()}
          onLoadRoomPacks={vi.fn()}
          onCreatePack={vi.fn()}
          onDeletePack={vi.fn()}
          onAddImage={vi.fn()}
          onRemoveImage={vi.fn()}
          onSetShortcode={vi.fn()}
          onImportPack={vi.fn()}
          onExportPack={vi.fn()}
        />
      );
      expect(screen.getByRole("alert").textContent).toBe(expectedText);
    }
  });

  test("rejects oversized or non-image upload files before reading bytes over IPC", async () => {
    const onAddImage = vi.fn();
    render(
      <ImagePacksSection
        imagePacks={populatedState()}
        rooms={[]}
        exportedPack={null}
        onRefresh={vi.fn()}
        onLoadRoomPacks={vi.fn()}
        onCreatePack={vi.fn()}
        onDeletePack={vi.fn()}
        onAddImage={onAddImage}
        onRemoveImage={vi.fn()}
        onSetShortcode={vi.fn()}
        onImportPack={vi.fn()}
        onExportPack={vi.fn()}
      />
    );

    const fileInput = screen.getByLabelText("Image file") as HTMLInputElement;
    const textFile = new File(["hello"], "notes.txt", { type: "text/plain" });
    fireEvent.change(fileInput, { target: { files: [textFile] } });
    expect(screen.getByRole("alert").textContent).toBe("Unsupported or invalid image data.");

    const hugeFile = new File([new Uint8Array(2 * 1024 * 1024 + 1)], "huge.png", {
      type: "image/png"
    });
    fireEvent.change(fileInput, { target: { files: [hugeFile] } });
    expect(screen.getByRole("alert").textContent).toBe("Unsupported or invalid image data.");
    expect(onAddImage).not.toHaveBeenCalled();
  });

  // #2537: a denied clipboard must not become an unhandled rejection.
  test("handles clipboard rejection when copying the exported pack (#2537)", async () => {
    const json = '{"pack":{"display_name":"My Pack"},"images":{}}';
    const { calls, rejections } = await withRejectingClipboard(() => {
      render(
        <ImagePacksSection
          imagePacks={populatedState()}
          rooms={[]}
          exportedPack={{ scope: { kind: "account" }, json }}
          onRefresh={vi.fn()}
          onLoadRoomPacks={vi.fn()}
          onCreatePack={vi.fn()}
          onDeletePack={vi.fn()}
          onAddImage={vi.fn()}
          onRemoveImage={vi.fn()}
          onSetShortcode={vi.fn()}
          onImportPack={vi.fn()}
          onExportPack={vi.fn()}
        />
      );

      fireEvent.click(screen.getByRole("button", { name: t("imagePacks.copyExported") }));
    });

    expect(calls).toEqual([json]);
    expect(rejections).toEqual([]);
    expect(screen.getByRole("button", { name: t("imagePacks.copyExported") })).toBeTruthy();
  });
});
