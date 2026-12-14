// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ignoreComposerKeyAction } from "../app/uiShared";
import { openExternalHttpUrl } from "../backend/linkMediaRuntime";
import type { ComposerPreview } from "../domain/coreEvents";
import type { MatrixPermalinkTarget } from "../domain/matrixPermalink";
import { documentFromText, plainBodyFromDocument } from "../domain/composerDocument";
import type { ComposerDocument } from "../domain/types";
import { IS_MAC_PLATFORM } from "../domain/composerKeyEvents";
import { Composer, ThreadComposer } from "./composer";
import {
  ComposerPreviewRendererContext,
  type RenderComposerPreview
} from "./ComposerPreviewPane";

vi.mock("../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../backend/linkMediaRuntime")>()),
  openExternalHttpUrl: vi.fn(async () => undefined)
}));

vi.mock("../backend/clipboardImageRuntime", () => ({
  readClipboardImageFile: vi.fn(async () => null)
}));

vi.mock("../backend/nativeFileDropRuntime", () => ({
  claimNativeDroppedFiles: vi.fn(async () => []),
  subscribeNativeFileDrops: vi.fn(() => () => undefined)
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

/** Core's answer for a draft, as the Tauri command returns it (synthetic). */
function formattedPreview(
  html: string,
  plainText: string
): Extract<ComposerPreview, { kind: "message" }> {
  return {
    kind: "message",
    body: plainText,
    message_kind: "text",
    sender_label: null,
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
  document,
  mathModeEnabled = true,
  codeBlockWrap,
  roomId,
  onOpenMatrixTarget,
  onSend = vi.fn(),
  onScheduleSend
}: {
  renderPreview?: RenderComposerPreview;
  text?: string;
  document?: ComposerDocument;
  mathModeEnabled?: boolean;
  codeBlockWrap?: boolean;
  roomId?: string | null;
  onOpenMatrixTarget?: (target: MatrixPermalinkTarget) => void;
  onSend?: (document: ComposerDocument) => void;
  onScheduleSend?: (sendAtMs: number, document: ComposerDocument) => void;
}) {
  const props = {
    composerMode: { kind: "plain" as const },
    isSending: false,
    roomName: "Synthetic room",
    document: document ?? documentFromText(text),
    onCancelReply: () => undefined,
    onSend,
    onScheduleSend,
    onDocumentChange: () => undefined,
    ...(codeBlockWrap !== undefined ? { codeBlockWrap } : {}),
    ...(roomId !== undefined ? { roomId } : {}),
    ...(onOpenMatrixTarget !== undefined ? { onOpenMatrixTarget } : {})
  };
  const tree = (math: boolean, draftKey: string) => {
    const composer = <Composer {...props} draftKey={draftKey} mathModeEnabled={math} />;
    return renderPreview ? (
      <ComposerPreviewRendererContext.Provider value={renderPreview}>
        {composer}
      </ComposerPreviewRendererContext.Provider>
    ) : (
      composer
    );
  };
  let current = { math: mathModeEnabled, draftKey: "room-a" };
  const rendered = render(tree(current.math, current.draftKey));
  const rerenderWith = (next: Partial<typeof current>) => {
    current = { ...current, ...next };
    rendered.rerender(tree(current.math, current.draftKey));
  };
  return {
    ...rendered,
    setMathMode: (math: boolean) => rerenderWith({ math }),
    setDraftKey: (draftKey: string) => rerenderWith({ draftKey }),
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

  it("carries mention chips on the ComposerDocument when scheduled from preview (#2473)", async () => {
    const onScheduleSend = vi.fn();
    const mentionDocument: ComposerDocument = {
      version: 2,
      inlines: [
        { kind: "text", text: "Hello " },
        {
          kind: "mention",
          target: {
            kind: "user",
            user_id: "@member1:example.invalid",
            display_label: "Member One"
          },
          display_label: "Member One"
        }
      ]
    };
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
      ...formattedPreview(
        'Hello <a href="https://matrix.to/#/%40member1%3Aexample.invalid">@Member One</a>',
        "Hello @Member One"
      ),
      mentioned_user_ids: ["@member1:example.invalid"]
    }));
    renderComposer({ renderPreview, document: mentionDocument, onScheduleSend });
    await openPreview();

    fireEvent.click(screen.getByRole("button", { name: "Send later" }));
    fireEvent.click(screen.getByRole("button", { name: "Schedule send" }));

    await waitFor(() => expect(onScheduleSend).toHaveBeenCalledTimes(1));
    expect(onScheduleSend.mock.calls[0][1]).toEqual(mentionDocument);
  });

  it("renders the sender display label on /me emotes (#2474)", async () => {
    const emotePreview: ComposerPreview = {
      ...formattedPreview("waves <em>slowly</em>", "waves *slowly*"),
      message_kind: "emote",
      sender_label: "Member 1"
    };
    const renderPreview = vi.fn<RenderComposerPreview>(async () => emotePreview);
    renderComposer({ renderPreview, text: "/me waves *slowly*", roomId: "!room:example.invalid" });
    const region = await openPreview();

    await waitFor(() =>
      expect(region.querySelector(".message-emote-sender")?.textContent).toBe("Member 1")
    );
    expect(region.querySelector(".message-emote-prefix")?.textContent).toBe("* Member 1");
    expect(renderPreview).toHaveBeenCalledWith(expect.anything(), "!room:example.invalid");
  });

  it("falls back to the bare emote marker when /me has no sender label (#2474)", async () => {
    const emotePreview: ComposerPreview = {
      ...formattedPreview("waves", "waves"),
      message_kind: "emote",
      sender_label: null
    };
    const renderPreview = vi.fn<RenderComposerPreview>(async () => emotePreview);
    renderComposer({ renderPreview, text: "/me waves" });
    const region = await openPreview();

    await waitFor(() => expect(region.querySelector(".message-emote-prefix")).not.toBeNull());
    expect(region.querySelector(".message-emote-sender")).toBeNull();
    expect(region.querySelector(".message-emote-prefix")?.textContent).toBe("* ");
  });

  it("respects the code-block wrap display setting (#2475)", async () => {
    const codePreview: ComposerPreview = {
      kind: "message",
      body: "const value = 42;",
      message_kind: "text",
      sender_label: null,
      spoiler_spans: [],
      formatted: {
        html: "<pre><code>const value = 42;</code></pre>",
        plain_text: "const value = 42;",
        code_blocks: [{ language: "ts", body: "const value = 42;" }]
      },
      link_ranges: [],
      mentioned_user_ids: [],
      mentions_room: false
    };
    const renderPreview = vi.fn<RenderComposerPreview>(async () => codePreview);
    renderComposer({
      renderPreview,
      text: "```ts\nconst value = 42;\n```",
      codeBlockWrap: false
    });
    const region = await openPreview();
    await waitFor(() => expect(region.querySelector(".message-code-block-pre")).not.toBeNull());

    expect(region.querySelector(".message-body")?.getAttribute("data-code-block-wrap")).toBeNull();
    expect(
      region.querySelector(".message-code-block-pre")?.getAttribute("data-code-block-wrap")
    ).toBe("false");

    cleanup();
    renderComposer({
      renderPreview,
      text: "```ts\nconst value = 42;\n```",
      codeBlockWrap: true
    });
    const wrappedRegion = await openPreview();
    await waitFor(() =>
      expect(wrappedRegion.querySelector(".message-code-block-pre")).not.toBeNull()
    );
    expect(wrappedRegion.querySelector(".message-body")?.getAttribute("data-code-block-wrap")).toBe(
      "true"
    );
    expect(
      wrappedRegion.querySelector(".message-code-block-pre")?.getAttribute("data-code-block-wrap")
    ).toBe("true");
  });

  it("routes matrix.to permalinks in-app instead of to the external browser (#2476)", async () => {
    const userPermalink = "https://matrix.to/#/%40member2%3Aexample.invalid";
    const roomPermalink =
      "https://matrix.to/#/%23lobby%3Aexample.invalid?via=example.invalid";
    const externalUrl = "https://example.invalid/docs";
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
      ...formattedPreview(
        `<a href="${userPermalink}">Member 2</a>, <a href="${roomPermalink}">#lobby:example.invalid</a>, and <a href="${externalUrl}">docs</a>`,
        "Member 2, #lobby:example.invalid, and docs"
      ),
      mentioned_user_ids: ["@member2:example.invalid"]
    }));
    const onOpenMatrixTarget = vi.fn();
    renderComposer({
      renderPreview,
      text: "@member2:example.invalid #lobby:example.invalid https://example.invalid/docs",
      onOpenMatrixTarget
    });
    const region = await openPreview();
    await waitFor(() => expect(region.querySelectorAll("a")).toHaveLength(3));

    fireEvent.click(screen.getByRole("link", { name: "@Member 2" }));
    expect(onOpenMatrixTarget).toHaveBeenCalledWith({
      kind: "user",
      userId: "@member2:example.invalid"
    });
    expect(openExternalHttpUrl).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("link", { name: "#lobby:example.invalid" }));
    expect(onOpenMatrixTarget).toHaveBeenCalledWith({
      kind: "room",
      roomIdOrAlias: "#lobby:example.invalid",
      viaServers: ["example.invalid"]
    });
    expect(openExternalHttpUrl).not.toHaveBeenCalled();

    // Ordinary non-matrix.to URLs still open externally.
    fireEvent.click(screen.getByRole("link", { name: "docs" }));
    expect(openExternalHttpUrl).toHaveBeenCalledWith(externalUrl);
    expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();
  });

  it("routes plain-text matrix.to permalinks in-app (#2476)", async () => {
    const permalink = "https://matrix.to/#/%40member2%3Aexample.invalid";
    const body = `Ask ${permalink}`;
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
      kind: "message",
      body,
      message_kind: "text",
      sender_label: null,
      spoiler_spans: [],
      formatted: null,
      link_ranges: [{ url: permalink, start_utf16: "Ask ".length, end_utf16: body.length }],
      mentioned_user_ids: [],
      mentions_room: false
    }));
    const onOpenMatrixTarget = vi.fn();
    renderComposer({ renderPreview, text: body, onOpenMatrixTarget });
    await openPreview();
    const link = await screen.findByRole("link", { name: permalink });

    fireEvent.click(link);
    expect(onOpenMatrixTarget).toHaveBeenCalledWith({
      kind: "user",
      userId: "@member2:example.invalid"
    });
    expect(openExternalHttpUrl).not.toHaveBeenCalled();
  });

  it("forwards roomId, codeBlockWrap, and onOpenMatrixTarget from ThreadComposer (#2474, #2475, #2476)", async () => {
    const roomPermalink = "https://matrix.to/#/%23thread-room%3Aexample.invalid";
    const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
      kind: "message",
      body: "code",
      message_kind: "emote",
      sender_label: "Thread Member",
      spoiler_spans: [],
      formatted: {
        html: `<pre><code>let x = 1;</code></pre><a href="${roomPermalink}">#thread-room:example.invalid</a>`,
        plain_text: "let x = 1; #thread-room:example.invalid",
        code_blocks: [{ language: "rust", body: "let x = 1;" }]
      },
      link_ranges: [],
      mentioned_user_ids: [],
      mentions_room: false
    }));
    const onOpenMatrixTarget = vi.fn();
    render(
      <ComposerPreviewRendererContext.Provider value={renderPreview}>
        <ThreadComposer
          canEdit
          document={documentFromText("/me code")}
          draftKey="thread-room:root"
          isSending={false}
          roomId="!thread-room:example.invalid"
          codeBlockWrap={false}
          resolveComposerKeyAction={ignoreComposerKeyAction}
          onDocumentChange={() => undefined}
          onOpenMatrixTarget={onOpenMatrixTarget}
          onSend={() => undefined}
        />
      </ComposerPreviewRendererContext.Provider>
    );
    const region = await openPreview();

    await waitFor(() =>
      expect(region.querySelector(".message-emote-sender")?.textContent).toBe("Thread Member")
    );
    expect(renderPreview).toHaveBeenCalledWith(expect.anything(), "!thread-room:example.invalid");
    expect(region.querySelector(".message-body")?.getAttribute("data-code-block-wrap")).toBeNull();
    expect(
      region.querySelector(".message-code-block-pre")?.getAttribute("data-code-block-wrap")
    ).toBe("false");

    fireEvent.click(screen.getByRole("link", { name: "#thread-room:example.invalid" }));
    expect(onOpenMatrixTarget).toHaveBeenCalledWith({
      kind: "room",
      roomIdOrAlias: "#thread-room:example.invalid",
      viaServers: []
    });
    expect(openExternalHttpUrl).not.toHaveBeenCalled();
  });

  it("handles clipboard rejection when copying a code block (#2477)", async () => {
    const writeText = vi.fn(async () => {
      throw new Error("clipboard denied");
    });
    const previousClipboard = navigator.clipboard;
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText }
    });
    const rejections: unknown[] = [];
    const onUnhandled = (reason: unknown) => {
      rejections.push(reason);
    };
    process.on("unhandledRejection", onUnhandled);
    try {
      const renderPreview = vi.fn<RenderComposerPreview>(async () => ({
        kind: "message",
        body: "fn main() {}",
        message_kind: "text",
        sender_label: null,
        spoiler_spans: [],
        formatted: {
          html: "<pre><code>fn main() {}</code></pre>",
          plain_text: "fn main() {}",
          code_blocks: [{ language: "rust", body: "fn main() {}" }]
        },
        link_ranges: [],
        mentioned_user_ids: [],
        mentions_room: false
      }));
      renderComposer({ renderPreview, text: "```rust\nfn main() {}\n```" });
      await openPreview();
      const copyButton = await screen.findByRole("button", { name: "Copy code" });

      fireEvent.click(copyButton);
      await new Promise((resolve) => setTimeout(resolve, 0));

      expect(writeText).toHaveBeenCalledWith("fn main() {}");
      expect(rejections).toEqual([]);
      expect(screen.queryByRole("region", { name: "Preview" })).not.toBeNull();
    } finally {
      process.off("unhandledRejection", onUnhandled);
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: previousClipboard
      });
    }
  });
});
