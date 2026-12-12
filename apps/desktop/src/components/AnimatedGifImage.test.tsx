// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import {
  AnimatedGifImage,
  MAX_INLINE_ANIMATED_GIF_BYTES,
  MAX_INLINE_ANIMATED_GIF_EDGE
} from "./AnimatedGifImage";

type MediaChangeListener = () => void;

function installMatchMedia(initialMatches: boolean) {
  let matches = initialMatches;
  const listeners = new Set<MediaChangeListener>();
  const mql = {
    get matches() {
      return matches;
    },
    media: "(prefers-reduced-motion: reduce)",
    addEventListener: (_event: string, listener: MediaChangeListener) => {
      listeners.add(listener);
    },
    removeEventListener: (_event: string, listener: MediaChangeListener) => {
      listeners.delete(listener);
    },
    addListener: (listener: MediaChangeListener) => listeners.add(listener),
    removeListener: (listener: MediaChangeListener) => listeners.delete(listener),
    onchange: null,
    dispatchEvent: () => true
  };
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn(() => mql)
  });
  return {
    setMatches(next: boolean) {
      matches = next;
      for (const listener of listeners) {
        listener();
      }
    }
  };
}

class FakeIntersectionObserver {
  static instances: FakeIntersectionObserver[] = [];
  private callback: IntersectionObserverCallback;
  constructor(callback: IntersectionObserverCallback) {
    this.callback = callback;
    FakeIntersectionObserver.instances.push(this);
  }
  observe() {}
  unobserve() {}
  disconnect() {}
  trigger(isIntersecting: boolean) {
    this.callback(
      [{ isIntersecting } as IntersectionObserverEntry],
      this as unknown as IntersectionObserver
    );
  }
}

describe("AnimatedGifImage (#2202)", () => {
  const originalMatchMedia = window.matchMedia;
  const originalIntersectionObserver = globalThis.IntersectionObserver;

  beforeEach(() => {
    FakeIntersectionObserver.instances = [];
    globalThis.IntersectionObserver =
      FakeIntersectionObserver as unknown as typeof IntersectionObserver;
  });

  afterEach(() => {
    cleanup();
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: originalMatchMedia
    });
    globalThis.IntersectionObserver = originalIntersectionObserver;
  });

  test("animates when visible and pauses to first frame when offscreen", () => {
    installMatchMedia(false);
    const label = "Party GIF";
    render(
      <AnimatedGifImage
        src="koushi-media://localhost/download/gif/1/2"
        stillSrc="koushi-media://localhost/download/gif-still/1/2"
        alt={label}
        width={320}
        height={240}
        byteSize={4096}
      />
    );
    const img = screen.getByRole("img", { name: label });
    // Before intersection fires, stays paused on first frame.
    expect(img.getAttribute("data-gif-playback")).toBe("paused");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif-still/1/2");

    act(() => {
      FakeIntersectionObserver.instances[0]?.trigger(true);
    });
    expect(img.getAttribute("data-gif-playback")).toBe("animated");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif/1/2");

    act(() => {
      FakeIntersectionObserver.instances[0]?.trigger(false);
    });
    expect(img.getAttribute("data-gif-playback")).toBe("paused");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif-still/1/2");
  });

  test("honors prefers-reduced-motion by showing the static first frame only", () => {
    const media = installMatchMedia(true);
    const label = "Reduced GIF";
    render(
      <AnimatedGifImage
        src="koushi-media://localhost/download/gif/1/2"
        stillSrc="koushi-media://localhost/download/gif-still/1/2"
        alt={label}
        alwaysVisible
      />
    );
    const img = screen.getByRole("img", { name: label });
    expect(img.getAttribute("data-gif-playback")).toBe("reduced-motion");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif-still/1/2");

    act(() => {
      media.setMatches(false);
    });
    expect(img.getAttribute("data-gif-playback")).toBe("animated");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif/1/2");
  });

  test("caps oversize inline GIFs to first frame while MediaViewer (alwaysVisible) plays them", () => {
    installMatchMedia(false);
    const label = "Huge GIF";
    const { rerender } = render(
      <AnimatedGifImage
        src="koushi-media://localhost/download/gif/1/3"
        stillSrc="koushi-media://localhost/download/gif-still/1/3"
        alt={label}
        width={MAX_INLINE_ANIMATED_GIF_EDGE + 1}
        height={1024}
        byteSize={MAX_INLINE_ANIMATED_GIF_BYTES + 1}
      />
    );
    const img = screen.getByRole("img", { name: label });
    act(() => {
      FakeIntersectionObserver.instances[0]?.trigger(true);
    });
    expect(img.getAttribute("data-gif-playback")).toBe("oversize");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif-still/1/3");

    rerender(
      <AnimatedGifImage
        src="koushi-media://localhost/download/gif/1/3"
        stillSrc="koushi-media://localhost/download/gif-still/1/3"
        alt={label}
        width={MAX_INLINE_ANIMATED_GIF_EDGE + 1}
        height={1024}
        byteSize={MAX_INLINE_ANIMATED_GIF_BYTES + 1}
        alwaysVisible
      />
    );
    expect(img.getAttribute("data-gif-playback")).toBe("animated");
    expect(img.getAttribute("src")).toBe("koushi-media://localhost/download/gif/1/3");
  });
});
