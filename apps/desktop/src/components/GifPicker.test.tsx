// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import type { GifPickerState } from "../domain/types";
import { GifPicker } from "./GifPicker";

const BASE_STATE: GifPickerState = {
  api_key_configured: true,
  key_mutation: { kind: "idle" },
  search: { kind: "idle" },
  media_cache: {}
};

function makeGif(id: string, title: string) {
  return {
    id,
    title,
    media_url: `https://media.giphy.com/media/${id}/giphy.gif`,
    preview_url: `https://media.giphy.com/media/${id}/200w.gif`,
    width: 320,
    height: 240,
    preview_width: 200,
    preview_height: 150
  };
}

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


  test("loads more pages with the current query and keeps existing results while loading", () => {
    const onQueryGifPicker = vi.fn();
    const page1 = makeGif("gif-1", "Party Cat");
    const page2 = makeGif("gif-2", "Dance Dog");

    const { rerender } = render(
      <GifPicker
        gifPickerState={{
          ...BASE_STATE,
          search: {
            kind: "ready",
            request_id: 1,
            query_kind: "trending",
            results: [page1],
            has_more: true,
            next_offset: 1
          }
        }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={vi.fn()}
        onSelectGif={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(onQueryGifPicker).toHaveBeenCalledWith("trending", "", 0, 24);
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    expect(onQueryGifPicker).toHaveBeenLastCalledWith("trending", "", 1, 24);

    // The first page stays rendered while the next page request is in flight.
    rerender(
      <GifPicker
        gifPickerState={{
          ...BASE_STATE,
          search: {
            kind: "loading_more",
            request_id: 2,
            query_kind: "trending",
            results: [page1],
            has_more: true,
            next_offset: 1,
            requested_offset: 1
          }
        }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={vi.fn()}
        onSelectGif={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByRole("button", { name: "Select GIF Party Cat" })).toBeTruthy();
    expect(screen.queryByTestId("gif-picker-loading")).toBeNull();
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();

    // Rust appends the next page into the ready result list.
    rerender(
      <GifPicker
        gifPickerState={{
          ...BASE_STATE,
          search: {
            kind: "ready",
            request_id: 2,
            query_kind: "trending",
            results: [page1, page2],
            has_more: false,
            next_offset: 2
          }
        }}
        onQueryGifPicker={onQueryGifPicker}
        onFetchRemoteGifMedia={vi.fn()}
        onSelectGif={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByRole("button", { name: "Select GIF Party Cat" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Select GIF Dance Dog" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  test("does not send a mismatched page request while a changed query is pending", () => {
    vi.useFakeTimers();
    try {
      const onQueryGifPicker = vi.fn();
      const page1 = makeGif("gif-1", "Party Cat");
      const renderPicker = (requestId: number, queryKind: "trending" | "search") => (
        <GifPicker
          gifPickerState={{
            ...BASE_STATE,
            search: {
              kind: "ready",
              request_id: requestId,
              query_kind: queryKind,
              results: [page1],
              has_more: true,
              next_offset: 1
            }
          }}
          onQueryGifPicker={onQueryGifPicker}
          onFetchRemoteGifMedia={vi.fn()}
          onSelectGif={vi.fn()}
          onClose={vi.fn()}
        />
      );

      const { rerender } = render(renderPicker(1, "trending"));
      expect(onQueryGifPicker).toHaveBeenCalledWith("trending", "", 0, 24);
      onQueryGifPicker.mockClear();

      const input = screen.getByTestId("gif-picker-search-input");
      fireEvent.change(input, { target: { value: "cats" } });

      // Before the debounce settles, the old ready page must not be paginated
      // with the new input text.
      fireEvent.click(screen.getByRole("button", { name: "Load more" }));
      expect(onQueryGifPicker).not.toHaveBeenCalled();

      act(() => {
        vi.advanceTimersByTime(250);
      });
      expect(onQueryGifPicker).toHaveBeenLastCalledWith("search", "cats", 0, 24);
      onQueryGifPicker.mockClear();

      // The fresh query is in flight; the old ready state is still stale.
      fireEvent.click(screen.getByRole("button", { name: "Load more" }));
      expect(onQueryGifPicker).not.toHaveBeenCalled();

      // Once Rust publishes the fresh query ready page, its next offset is valid.
      rerender(renderPicker(2, "search"));
      fireEvent.click(screen.getByRole("button", { name: "Load more" }));
      expect(onQueryGifPicker).toHaveBeenLastCalledWith("search", "cats", 1, 24);
    } finally {
      vi.useRealTimers();
    }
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
