// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import type { GifPickerState } from "../domain/types";
import { GifPicker } from "./GifPicker";

const BASE_STATE: GifPickerState = {
  api_key_configured: true,
  key_mutation: { kind: "idle" },
  search: { kind: "idle" },
  media_cache: {}
};

describe("GifPicker (#2202)", () => {
  afterEach(() => {
    cleanup();
  });

  test("shows missing-key state with settings button when API key is not configured", () => {
    const onQueryGifPicker = vi.fn();
    const onOpenSettings = vi.fn();
    const onClose = vi.fn();

    render(
      <GifPicker
        gifPickerState={{ ...BASE_STATE, api_key_configured: false }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={vi.fn()}
        onSelectGif={vi.fn()}
        onOpenSettings={onOpenSettings}
        onClose={onClose}
      />
    );

    expect(screen.getByTestId("gif-picker-missing-key")).toBeTruthy();
    expect(onQueryGifPicker).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Open App Settings" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  test("queries trending on open and selects a GIF tile cleanly", () => {
    const onQueryGifPicker = vi.fn();
    const onFetchRemoteGifMedia = vi.fn();
    const onSelectGif = vi.fn();
    const onClose = vi.fn();

    const result = {
      id: "gif-1",
      title: "Party Cat",
      media_url: "https://media.giphy.com/media/gif1/giphy.gif",
      preview_url: "https://media.giphy.com/media/gif1/200w.gif",
      width: 320,
      height: 240,
      preview_width: 200,
      preview_height: 150
    };

    render(
      <GifPicker
        gifPickerState={{
          ...BASE_STATE,
          search: {
            kind: "ready",
            request_id: 1,
            query_kind: "trending",
            results: [result],
            has_more: false,
            next_offset: 1
          }
        }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={onFetchRemoteGifMedia}
        onSelectGif={onSelectGif}
        onClose={onClose}
      />
    );

    expect(onQueryGifPicker).toHaveBeenCalledWith("trending", "", 0, 24);
    expect(onFetchRemoteGifMedia).toHaveBeenCalledWith(result.preview_url);

    fireEvent.click(screen.getByRole("button", { name: "Select GIF Party Cat" }));
    expect(onSelectGif).toHaveBeenCalledWith(result);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  test("shows clear offline error state with retry and empty-results state", () => {
    const onQueryGifPicker = vi.fn();

    const { rerender } = render(
      <GifPicker
        gifPickerState={{
          ...BASE_STATE,
          search: {
            kind: "failed",
            request_id: 2,
            query_kind: "trending",
            failure_kind: "offline_or_unreachable"
          }
        }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={vi.fn()}
        onSelectGif={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(screen.getByTestId("gif-picker-error").textContent).toContain("Could not reach Giphy");
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onQueryGifPicker).toHaveBeenCalledTimes(2);

    rerender(
      <GifPicker
        gifPickerState={{
          ...BASE_STATE,
          search: {
            kind: "ready",
            request_id: 3,
            query_kind: "search",
            results: [],
            has_more: false,
            next_offset: 0
          }
        }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={vi.fn()}
        onSelectGif={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId("gif-picker-empty").textContent).toContain("No GIFs found");
  });
});
