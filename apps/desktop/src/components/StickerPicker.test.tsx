// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { StickerPicker } from "./StickerPicker";
import { EmojiPicker } from "./EmojiPicker";
import { ImagePacksRuntimeContext, type CustomPackSection } from "./CustomEmojiImage";

afterEach(cleanup);

const samplePacks: CustomPackSection[] = [
  {
    id: "account",
    label: "Personal Stickers",
    scopeKind: "account",
    items: [
      {
        shortcode: "wave",
        body: "Friendly wave",
        url: "mxc://example.invalid/wave",
        info: { mimetype: "image/png", w: 128, h: 128 }
      },
      {
        shortcode: "cheer",
        body: "Happy cheer",
        url: "mxc://example.invalid/cheer"
      }
    ]
  }
];

describe("StickerPicker (#52)", () => {
  test("renders packs, filters by search query, and dispatches sticker selection", () => {
    const onSelectSticker = vi.fn();
    const onClose = vi.fn();
    const requestThumbnail = vi.fn();

    render(
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail }}>
        <StickerPicker
          packs={samplePacks}
          onSelectSticker={onSelectSticker}
          onClose={onClose}
        />
      </ImagePacksRuntimeContext.Provider>
    );

    expect(screen.getByText("Personal Stickers")).toBeTruthy();
    expect(screen.getByText(":wave:")).toBeTruthy();
    expect(screen.getByText(":cheer:")).toBeTruthy();
    expect(requestThumbnail).toHaveBeenCalledWith("mxc://example.invalid/wave");

    fireEvent.change(screen.getByRole("textbox", { name: /search stickers/i }), {
      target: { value: "cheer" }
    });
    expect(screen.queryByText(":wave:")).toBeNull();
    expect(screen.getByText(":cheer:")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /happy cheer/i }));
    expect(onSelectSticker).toHaveBeenCalledWith({
      shortcode: "cheer",
      body: "Happy cheer",
      url: "mxc://example.invalid/cheer"
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  test("renders empty hint when no sticker packs are available", () => {
    render(
      <StickerPicker packs={[]} onSelectSticker={vi.fn()} onClose={vi.fn()} />
    );

    expect(screen.getByText(/no sticker packs yet/i)).toBeTruthy();
  });

  test("EmojiPicker surfaces custom packs and selects :shortcode:", () => {
    const onSelect = vi.fn();
    const onClose = vi.fn();
    render(
      <ImagePacksRuntimeContext.Provider value={{ requestThumbnail: vi.fn() }}>
        <EmojiPicker
          customEmojiPacks={samplePacks}
          onSelect={onSelect}
          onClose={onClose}
        />
      </ImagePacksRuntimeContext.Provider>
    );

    const customButton = screen.getByRole("button", { name: ":wave:" });
    fireEvent.click(customButton);
    expect(onSelect).toHaveBeenCalledWith(":wave:");
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
