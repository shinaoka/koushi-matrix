// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ComposerPreview } from "../domain/coreEvents";
import { documentFromText, plainBodyFromDocument } from "../domain/composerDocument";
import type { ComposerDocument } from "../domain/types";
import { IS_MAC_PLATFORM } from "../domain/composerKeyEvents";
import { Composer } from "./composer";
import {
  ComposerPreviewRendererContext,
  type RenderComposerPreview
} from "./ComposerPreviewPane";

vi.mock("../backend/clipboardImageRuntime", () => ({
  readClipboardImageFile: vi.fn(async () => null)
}));

vi.mock("../backend/nativeFileDropRuntime", () => ({
  claimNativeDroppedFiles: vi.fn(async () => []),
  subscribeNativeFileDrops: vi.fn(() => () => undefined)
}));

afterEach(() => {
  cleanup();
});

/** Core's answer for a draft, as the Tauri command returns it (synthetic). */
function formattedPreview(html: string, plainText: string): ComposerPreview {
  return {
    kind: "message",
    body: plainText,
    message_kind: "text",
    spoiler_spans: [],
    formatted: { html, plain_text: plainText, code_blocks: [] },
    link_ranges: [],
    mentioned_user_ids: [],
    mentions_room: false
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

function renderComposer({
  renderPreview,
  text = "**bold** draft",
  mathModeEnabled = true,
  onSend = vi.fn()
}: {
  renderPreview?: RenderComposerPreview;
  text?: string;
  mathModeEnabled?: boolean;
  onSend?: (document: ComposerDocument) => void;
}) {
  const props = {
    composerMode: { kind: "plain" as const },
    isSending: false,
    roomName: "Synthetic room",
    document: documentFromText(text),
    onCancelReply: () => undefined,
    onSend,
    onDocumentChange: () => undefined
  };
  const tree = (math: boolean) =>
    renderPreview ? (
      <ComposerPreviewRendererContext.Provider value={renderPreview}>
        <Composer {...props} mathModeEnabled={math} />
      </ComposerPreviewRendererContext.Provider>
    ) : (
      <Composer {...props} mathModeEnabled={math} />
    );
  const rendered = render(tree(mathModeEnabled));
  return {
    ...rendered,
    setMathMode: (math: boolean) => rendered.rerender(tree(math)),
    editor: () => rendered.container.querySelector<HTMLElement>(".composer-inline-editor")!
  };
}

describe("Composer preview (#2341)", () => {
  it("offers no Preview without a Core renderer", () => {
    renderComposer({});
    expect(screen.queryByRole("button", { name: "Preview" })).toBeNull();
  });

  it("swaps the editor for Core's rendering of the same draft and back", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview("<strong>bold</strong> draft", "bold draft")
    );
    const { editor } = renderComposer({ renderPreview });
    const toggle = screen.getByRole("button", { name: "Preview" });
    expect(toggle.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(toggle);

    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(renderPreview).toHaveBeenCalledTimes(1);
    expect(plainBodyFromDocument(renderPreview.mock.calls[0][0])).toBe("**bold** draft");
    const region = await screen.findByRole("region", { name: "Preview" });
    await waitFor(() => expect(region.querySelector("strong")?.textContent).toBe("bold"));
    expect(region.querySelector(".message-body")).not.toBeNull();
    // The editor is hidden, not unmounted: the DOM-owned draft is untouched.
    expect(editor().hidden).toBe(true);
    expect(editor().textContent).toBe("**bold** draft");
    expect(screen.getByRole("button", { name: "Bold" })).toHaveProperty("disabled", true);

    fireEvent.click(toggle);

    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
    expect(editor().textContent).toBe("**bold** draft");
    expect(screen.getByRole("button", { name: "Bold" })).toHaveProperty("disabled", false);
  });

  it("returns to editing on Escape", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({ kind: "empty" }));
    const { editor } = renderComposer({ renderPreview, text: "" });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    const region = await screen.findByRole("region", { name: "Preview" });
    expect(await screen.findByText("Nothing to preview")).toBeTruthy();

    fireEvent.keyDown(region, { key: "Escape" });

    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
  });

  it("switches both ways with Cmd/Ctrl+Shift+P", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview("<strong>bold</strong> draft", "bold draft")
    );
    const { editor } = renderComposer({ renderPreview });
    const toggleKey = {
      key: "P",
      shiftKey: true,
      ctrlKey: !IS_MAC_PLATFORM,
      metaKey: IS_MAC_PLATFORM
    };

    fireEvent.keyDown(editor(), toggleKey);
    const region = await screen.findByRole("region", { name: "Preview" });
    expect(editor().hidden).toBe(true);

    fireEvent.keyDown(region, toggleKey);
    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
    expect(editor().textContent).toBe("**bold** draft");
  });

  it("returns to editing on a click in the text, but not on a link", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview(
        '<strong>bold</strong> and <a href="https://example.invalid/">a link</a>',
        "bold and a link"
      )
    );
    const { editor } = renderComposer({ renderPreview });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    const region = await screen.findByRole("region", { name: "Preview" });
    await waitFor(() => expect(region.querySelector("a")).not.toBeNull());

    fireEvent.click(region.querySelector("a")!);
    expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();

    fireEvent.click(region.querySelector("strong")!);
    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
  });

  it("says a command is not previewed", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({ kind: "notPreviewable" }));
    renderComposer({ renderPreview, text: "/join #lobby:example.invalid" });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    expect(await screen.findByText("Commands are not previewed")).toBeTruthy();
  });

  it("re-renders when math mode changes and never shows a stale answer", async () => {
    const first = deferred<ComposerPreview>();
    const second = deferred<ComposerPreview>();
    const renderPreview = vi
      .fn<RenderComposerPreview>()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const { setMathMode } = renderComposer({ renderPreview, text: "area $x^2$" });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    setMathMode(false);
    expect(renderPreview).toHaveBeenCalledTimes(2);

    await act(async () => {
      second.resolve(formattedPreview("area <code>$x^2$</code>", "area $x^2$"));
      await second.promise;
    });
    await act(async () => {
      first.resolve(formattedPreview('area <span data-mx-maths="x^2">x^2</span>', "area x^2"));
      await first.promise;
    });

    const region = screen.getByRole("region", { name: "Preview" });
    expect(region.querySelector("code")?.textContent).toBe("$x^2$");
    expect(region.querySelector("[data-mx-maths]")).toBeNull();
  });

  it("returns to writing when the draft is sent from the preview", async () => {
    const onSend = vi.fn();
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview("<em>sent</em>", "sent")
    );
    const { editor } = renderComposer({ renderPreview, text: "*sent*", onSend });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    await screen.findByRole("region", { name: "Preview" });

    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(onSend).toHaveBeenCalledTimes(1);
    expect(plainBodyFromDocument(onSend.mock.calls[0][0])).toBe("*sent*");
    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
  });
});
