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
import type { OpenMatrixTargetHandler } from "./timeline/TimelineMessageBody";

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
function formattedPreview(
  html: string,
  plainText: string,
  codeBlocks: { language: string | null; body: string }[] = [],
  senderLabel: string | null = null
): ComposerPreview {
  return {
    kind: "message",
    body: plainText,
    message_kind: "text",
    spoiler_spans: [],
    formatted: { html, plain_text: plainText, code_blocks: codeBlocks },
    link_ranges: [],
    mentioned_user_ids: [],
    mentions_room: false,
    sender_label: senderLabel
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
  codeBlockWrap = true,
  onSend = vi.fn(),
  onScheduleSend,
  onOpenMatrixTarget
}: {
  renderPreview?: RenderComposerPreview;
  text?: string;
  mathModeEnabled?: boolean;
  codeBlockWrap?: boolean;
  onSend?: (document: ComposerDocument) => void;
  onScheduleSend?: (sendAtMs: number, document: ComposerDocument) => void;
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
}) {
  const props = {
    composerMode: { kind: "plain" as const },
    isSending: false,
    roomName: "Synthetic room",
    document: documentFromText(text),
    onCancelReply: () => undefined,
    onSend,
    onScheduleSend,
    onOpenMatrixTarget,
    onDocumentChange: () => undefined
  };
  const tree = (math: boolean, draftKey: string, wrap: boolean) => {
    const composer = (
      <Composer
        {...props}
        draftKey={draftKey}
        mathModeEnabled={math}
        codeBlockWrap={wrap}
      />
    );
    return renderPreview ? (
      <ComposerPreviewRendererContext.Provider value={renderPreview}>
        {composer}
      </ComposerPreviewRendererContext.Provider>
    ) : (
      composer
    );
  };
  let current = { math: mathModeEnabled, draftKey: "room-a", codeBlockWrap };
  const rendered = render(tree(current.math, current.draftKey, current.codeBlockWrap));
  const rerenderWith = (next: Partial<typeof current>) => {
    current = { ...current, ...next };
    rendered.rerender(tree(current.math, current.draftKey, current.codeBlockWrap));
  };
  return {
    ...rendered,
    setMathMode: (math: boolean) => rerenderWith({ math }),
    setDraftKey: (draftKey: string) => rerenderWith({ draftKey }),
    setCodeBlockWrap: (codeBlockWrap: boolean) => rerenderWith({ codeBlockWrap }),
    editor: () => rendered.container.querySelector<HTMLElement>(".composer-inline-editor")!
  };
}

async function openPreview() {
  fireEvent.click(screen.getByRole("button", { name: "Preview" }));
  return screen.findByRole("region", { name: "Preview" });
}

const TOGGLE_KEY = {
  key: "P",
  shiftKey: true,
  ctrlKey: !IS_MAC_PLATFORM,
  metaKey: IS_MAC_PLATFORM
};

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
    const toggleKey = TOGGLE_KEY;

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

  it("opens a matrix.to link in the app rather than the browser", async () => {
    const onOpenMatrixTarget = vi.fn();
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview(
        '<a href="https://matrix.to/#/%40member2%3Aexample.invalid">Member 2</a>',
        "Member 2"
      )
    );
    renderComposer({ renderPreview, onOpenMatrixTarget });
    const region = await openPreview();
    await waitFor(() => expect(region.querySelector("a")).not.toBeNull());

    fireEvent.click(region.querySelector("a")!);

    expect(onOpenMatrixTarget).toHaveBeenCalledWith({
      kind: "user",
      userId: "@member2:example.invalid"
    });
    expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();
  });

  it("says a command is not previewed", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({ kind: "notPreviewable" }));
    renderComposer({ renderPreview, text: "/join #lobby:example.invalid" });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    expect(await screen.findByText("Commands are not previewed")).toBeTruthy();
  });

  it("leads an emote with Core's room-aware sender label", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
      ...formattedPreview("waves", "waves", [], "Member 1"),
      message_kind: "emote"
    }));
    renderComposer({ renderPreview, text: "/me waves" });
    const region = await openPreview();
    await waitFor(() =>
      expect(region.querySelector(".message-emote-sender")?.textContent).toBe("Member 1")
    );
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

  it("leaves a composition's keys alone in the editor and in the preview", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview("<strong>bold</strong> draft", "bold draft")
    );
    const { editor } = renderComposer({ renderPreview });

    fireEvent.keyDown(editor(), { ...TOGGLE_KEY, isComposing: true, keyCode: 229 });
    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(renderPreview).not.toHaveBeenCalled();

    const region = await openPreview();
    fireEvent.keyDown(region, { ...TOGGLE_KEY, isComposing: true, keyCode: 229 });
    fireEvent.keyDown(region, { key: "Escape", isComposing: true, keyCode: 229 });
    expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();
  });

  it("keeps the preview open for a click on a spoiler or one that ends a selection", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
      ...formattedPreview(
        '<span data-mx-spoiler="">hidden</span> and <strong>shown</strong>',
        "hidden and shown"
      ),
      spoiler_spans: [{ start_utf16: 0, end_utf16: 6 }]
    }));
    renderComposer({ renderPreview, text: "||hidden|| and **shown**" });
    const region = await openPreview();
    await waitFor(() => expect(region.querySelector(".message-spoiler")).not.toBeNull());

    fireEvent.click(region.querySelector(".message-spoiler")!);
    expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();

    const shown = region.querySelector("strong")!;
    const selection = window.getSelection()!;
    const range = window.document.createRange();
    range.selectNodeContents(shown);
    selection.removeAllRanges();
    selection.addRange(range);
    fireEvent.click(shown);
    expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();

    selection.removeAllRanges();
    fireEvent.click(shown);
    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
  });

  it("opens another room's draft for writing, not in a preview", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({ kind: "empty" }));
    const { editor, setDraftKey } = renderComposer({ renderPreview });
    await openPreview();

    setDraftKey("room-b");

    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
    expect(screen.getByRole("button", { name: "Preview" }).getAttribute("aria-pressed")).toBe(
      "false"
    );
  });

  it("keeps the shown answer while a newer one renders", async () => {
    const second = deferred<ComposerPreview>();
    const renderPreview = vi
      .fn<RenderComposerPreview>()
      .mockResolvedValueOnce(formattedPreview("<strong>first</strong>", "first"))
      .mockReturnValueOnce(second.promise);
    const { setMathMode } = renderComposer({ renderPreview, text: "**first**" });
    const region = await openPreview();
    await waitFor(() => expect(region.querySelector("strong")?.textContent).toBe("first"));
    expect(region.getAttribute("aria-busy")).toBe("false");

    setMathMode(false);

    expect(region.querySelector("strong")?.textContent).toBe("first");
    expect(region.getAttribute("aria-busy")).toBe("true");
    await act(async () => {
      second.resolve(formattedPreview("<em>second</em>", "second"));
      await second.promise;
    });
    expect(region.querySelector("em")?.textContent).toBe("second");
    expect(region.getAttribute("aria-busy")).toBe("false");
  });

  it("draws code blocks with the display wrapping setting", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview(
        "<pre><code>a long line</code></pre>",
        "a long line",
        [{ language: null, body: "a long line" }]
      )
    );
    const { setCodeBlockWrap } = renderComposer({
      renderPreview,
      codeBlockWrap: true,
      text: "```\na long line\n```"
    });
    const region = await openPreview();
    await waitFor(() => expect(region.querySelector("pre")?.textContent).toBe("a long line"));
    expect(region.querySelector(".message-body")?.getAttribute("data-code-block-wrap")).toBe(
      "true"
    );
    expect(region.querySelector("pre")?.getAttribute("data-code-block-wrap")).toBe("true");
    expect(renderPreview).toHaveBeenCalledTimes(1);

    setCodeBlockWrap(false);

    // Wrapping is display-only: the shown answer redraws without asking Core again.
    expect(renderPreview).toHaveBeenCalledTimes(1);
    expect(region.querySelector(".message-body")?.getAttribute("data-code-block-wrap")).toBeNull();
    expect(region.querySelector("pre")?.getAttribute("data-code-block-wrap")).toBe("false");
  });

  it("says so when the preview cannot be rendered", async () => {
    const renderPreview = vi.fn<RenderComposerPreview>(async () => {
      throw new Error("synthetic failure");
    });
    renderComposer({ renderPreview });
    const region = await openPreview();

    expect(await screen.findByText("The preview could not be shown")).toBeTruthy();
    expect(region.getAttribute("aria-busy")).toBe("false");
  });

  it("returns to writing when the draft is scheduled from the preview", async () => {
    const onScheduleSend = vi.fn();
    const renderPreview = vi.fn<RenderComposerPreview>(async () =>
      formattedPreview("<em>later</em>", "later")
    );
    const { editor } = renderComposer({ renderPreview, text: "*later*", onScheduleSend });
    await openPreview();

    fireEvent.click(screen.getByRole("button", { name: "Send later" }));
    fireEvent.click(screen.getByRole("button", { name: "Schedule send" }));

    await waitFor(() => expect(onScheduleSend).toHaveBeenCalledTimes(1));
    expect(plainBodyFromDocument(onScheduleSend.mock.calls[0][1])).toBe("*later*");
    expect(screen.queryByRole("region", { name: "Preview" })).toBeNull();
    expect(editor().hidden).toBe(false);
  });
});
