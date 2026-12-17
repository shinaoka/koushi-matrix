// @vitest-environment jsdom

import { useState } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { MentionCandidate } from "../domain/projectionTypes";
import { documentFromText, plainBodyFromDocument } from "../domain/composerDocument";
import type {
  ComposerDocument,
  ComposerDraftRevision,
  ComposerResolvedAction,
  ComposerResolverOptions,
  ResolveComposerKeyAction
} from "../domain/types";
import type { ComposerModeProp } from "../app/uiShared";
import { readClipboardImageFile } from "../backend/clipboardImageRuntime";
import { setActiveLocaleProfile, t } from "../i18n/messages";
import {
  claimNativeDroppedFiles,
  subscribeNativeFileDrops,
  type NativeFileDropEvent
} from "../backend/nativeFileDropRuntime";
import { Composer, ThreadComposer } from "./composer";
import {
  inlineMentionEditorSelection,
  setInlineMentionEditorSelection
} from "./ImeTextControl";

function textChange(callback: (value: string) => void) {
  return (document: ComposerDocument) => callback(plainBodyFromDocument(document));
}

function textSend(callback: (value: string) => void | Promise<void>) {
  return (document: ComposerDocument) => callback(plainBodyFromDocument(document));
}

function changeEditorText(editor: Element, text: string) {
  const control = editor as HTMLDivElement;
  if (control.dataset.composing === "true") {
    let textNode = control.querySelector<HTMLElement>("[data-composer-text]");
    if (!textNode) {
      textNode = document.createElement("span");
      textNode.dataset.composerText = "";
      control.append(textNode);
    }
    textNode.textContent = text;
    fireEvent.input(control, { inputType: "insertCompositionText", isComposing: true });
    return;
  }
  setInlineMentionEditorSelection(control, 0, control.textContent?.length ?? 0);
  fireEvent(
    control,
    new InputEvent("beforeinput", {
      bubbles: true,
      cancelable: true,
      inputType: "insertText",
      data: text
    })
  );
}

afterEach(() => {
  cleanup();
  setActiveLocaleProfile("en");
  vi.useRealTimers();
  vi.mocked(readClipboardImageFile).mockClear();
  vi.mocked(claimNativeDroppedFiles).mockClear();
  vi.mocked(subscribeNativeFileDrops).mockClear();
});

vi.mock("../backend/clipboardImageRuntime", () => ({
  readClipboardImageFile: vi.fn(async () => null)
}));

const nativeFileDropHandlers = new Set<(event: NativeFileDropEvent) => void>();
vi.mock("../backend/nativeFileDropRuntime", () => ({
  claimNativeDroppedFiles: vi.fn(async () => []),
  subscribeNativeFileDrops: vi.fn((handler: (event: NativeFileDropEvent) => void) => {
    nativeFileDropHandlers.add(handler);
    return () => nativeFileDropHandlers.delete(handler);
  })
}));

function emitNativeFileDrop(event: NativeFileDropEvent) {
  act(() => {
    for (const handler of Array.from(nativeFileDropHandlers)) handler(event);
  });
}

function placeComposer(container: HTMLElement) {
  const section = container.querySelector<HTMLElement>(".composer")!;
  section.getBoundingClientRect = () => new DOMRect(100, 500, 600, 120);
  return section;
}

describe("Composer", () => {
  const mentionCandidates: MentionCandidate[] = [
    {
      key: "@alice:example.invalid",
      label: "Alice",
      target: {
        kind: "user",
        user_id: "@alice:example.invalid",
        display_label: "Alice"
      }
    },
    {
      key: "@bob:example.invalid",
      label: "Bob",
      target: {
        kind: "user",
        user_id: "@bob:example.invalid",
        display_label: "Bob"
      }
    },
    {
      key: "roomMention",
      label: "@room",
      target: {
        kind: "roomMention",
        display_label: "room"
      }
    }
  ];

  it("shows the selected account as the sender only when account identity is supplied", () => {
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document: documentFromText(""),
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(() => undefined)
    };
    const { container, rerender } = render(
      <Composer
        {...props}
        sendingAccount={{
          name: "Member 1",
          userId: "@member-one:example.invalid",
          colorClassName: "avatar-c4"
        }}
      />
    );

    const sendingAs = container.querySelector(".composer-tools .composer-sending-as");
    expect(sendingAs?.textContent).toBe("@member-one:example.invalid");
    expect(sendingAs?.getAttribute("aria-label")).toBe(
      "Sending as Member 1 (@member-one:example.invalid)"
    );
    expect(container.querySelector(".composer-sending-as-dot")?.classList.contains("avatar-c4")).toBe(true);

    rerender(<Composer {...props} />);
    expect(container.querySelector(".composer-sending-as")).toBeNull();
  });

  it("marks an assistant-staged draft and lets the user dismiss only the marker (#1644)", () => {
    const onDismiss = vi.fn();
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document: documentFromText("Staged by the assistant"),
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(() => undefined)
    };
    const { container, rerender } = render(
      <Composer
        {...props}
        assistantDraft={{ client_name: "claude-code", revision: "7" as never }}
        onDismissAssistantDraft={onDismiss}
      />
    );
    const marker = container.querySelector(".composer-assistant-draft");
    expect(marker?.textContent).toContain("Drafted by claude-code. Review it before sending.");
    fireEvent.click(screen.getByRole("button", { name: "Hide assistant label" }));
    expect(onDismiss).toHaveBeenCalledTimes(1);
    expect(container.querySelector(".composer-inline-editor")?.textContent).toContain(
      "Staged by the assistant"
    );

    rerender(<Composer {...props} />);
    expect(container.querySelector(".composer-assistant-draft")).toBeNull();
  });

  it("adopts a staged draft into the open empty composer without moving focus (#1644)", () => {
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(() => undefined)
    };
    const outside = document.createElement("button");
    document.body.append(outside);
    const { container, rerender } = render(
      <Composer {...props} draftKey={"room\u00000\u0000"} document={documentFromText("")} />
    );
    outside.focus();
    rerender(
      <Composer
        {...props}
        draftKey={"room\u00000\u00007"}
        document={documentFromText("From the assistant")}
        assistantDraft={{ client_name: "claude-code", revision: "7" as never }}
      />
    );
    const editor = container.querySelector(".composer-inline-editor");
    expect(editor?.textContent).toContain("From the assistant");
    expect(document.activeElement).toBe(outside);
    outside.remove();
  });

  it("stages ordinary files dropped on every composer region in deterministic order", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const pdf = new File(["pdf"], "document.pdf", { type: "application/pdf" });
    const archive = new File(["zip"], "archive.zip", { type: "application/zip" });
    const dataTransfer = {
      files: [pdf, archive],
      items: [
        { kind: "file", type: pdf.type },
        { kind: "file", type: archive.type }
      ],
      types: ["Files"]
    };
    const targets = [
      container.querySelector(".composer-inline-editor"),
      container.querySelector(".composer-tools"),
      container.querySelector(".composer-footer"),
      container.querySelector(".composer")
    ];

    for (const target of targets) {
      expect(target).not.toBeNull();
      fireEvent.drop(target!, { dataTransfer });
    }

    await waitFor(() => expect(onAttachFiles).toHaveBeenCalledTimes(4));
    for (const [files] of onAttachFiles.mock.calls) {
      expect(files.map((file) => file.name)).toEqual(["document.pdf", "archive.zip"]);
    }
  });

  it("stages an image the webview exposes on paste without asking the native clipboard", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const image = new File(["png"], "image.png", { type: "image/png" });

    fireEvent.paste(container.querySelector(".composer-inline-editor")!, {
      clipboardData: {
        files: [image],
        items: [{ kind: "file", type: image.type }],
        types: ["Files"],
        getData: () => ""
      }
    });

    await waitFor(() => expect(onAttachFiles).toHaveBeenCalledTimes(1));
    expect(onAttachFiles.mock.calls[0]?.[0]).toEqual([image]);
    expect(readClipboardImageFile).not.toHaveBeenCalled();
  });

  it("stages the native clipboard image when the webview paste carries nothing", async () => {
    const image = new File(["png"], "image.png", { type: "image/png" });
    vi.mocked(readClipboardImageFile).mockResolvedValueOnce(image);
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const onDocumentChange = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(onDocumentChange)}
      />
    );

    // WebKitGTK shape for an image-only clipboard: no types, items, or files.
    fireEvent.paste(container.querySelector(".composer-inline-editor")!, {
      clipboardData: { files: [], items: [], types: [], getData: () => "" }
    });

    await waitFor(() => expect(onAttachFiles).toHaveBeenCalledTimes(1));
    expect(onAttachFiles.mock.calls[0]?.[0]).toEqual([image]);
    expect(onDocumentChange).not.toHaveBeenCalled();
  });

  it("drops a native clipboard image that resolves after the composer target changed", async () => {
    let resolveImage: (file: File | null) => void = () => undefined;
    vi.mocked(readClipboardImageFile).mockReturnValueOnce(
      new Promise((resolve) => {
        resolveImage = resolve;
      })
    );
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document: documentFromText(""),
      onAttachFiles,
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(() => undefined)
    };
    const { container, rerender } = render(<Composer {...props} draftKey="room-a" />);

    fireEvent.paste(container.querySelector(".composer-inline-editor")!, {
      clipboardData: { files: [], items: [], types: [], getData: () => "" }
    });
    rerender(<Composer {...props} draftKey="room-b" />);
    await act(async () => {
      resolveImage(new File(["png"], "image.png", { type: "image/png" }));
    });

    expect(onAttachFiles).not.toHaveBeenCalled();
  });

  it("keeps text pastes on the editor path and never reads the native clipboard", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    fireEvent.paste(container.querySelector(".composer-inline-editor")!, {
      clipboardData: {
        files: [],
        items: [{ kind: "string", type: "text/plain" }],
        types: ["text/plain"],
        getData: () => "hello"
      }
    });

    await act(async () => undefined);
    expect(readClipboardImageFile).not.toHaveBeenCalled();
    expect(onAttachFiles).not.toHaveBeenCalled();
  });

  it("stages files from a native drop that lands on the composer", async () => {
    const dropped = new File(["png"], "shot.png", { type: "image/png" });
    vi.mocked(claimNativeDroppedFiles).mockResolvedValueOnce([dropped]);
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container, unmount } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const section = placeComposer(container);

    emitNativeFileDrop({ kind: "over", x: 300, y: 550 });
    expect(section.dataset.fileDragOver).toBe("true");
    emitNativeFileDrop({ kind: "over", x: 300, y: 100 });
    expect(section.dataset.fileDragOver).toBe("false");
    emitNativeFileDrop({ kind: "drop", x: 300, y: 550 });

    await waitFor(() => expect(onAttachFiles).toHaveBeenCalledTimes(1));
    expect(onAttachFiles.mock.calls[0]?.[0]).toEqual([dropped]);
    expect(section.dataset.fileDragOver).toBe("false");

    unmount();
    expect(nativeFileDropHandlers.size).toBe(0);
  });

  it("leaves a native drop outside the composer unclaimed", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    placeComposer(container);

    emitNativeFileDrop({ kind: "drop", x: 300, y: 100 });

    await act(async () => undefined);
    expect(claimNativeDroppedFiles).not.toHaveBeenCalled();
    expect(onAttachFiles).not.toHaveBeenCalled();
  });

  it("does not invite a file drop into an editor-only composer (#1904)", () => {
    // An inline message edit, a scheduled-send edit and an upload caption are
    // all editor-only: none of them can carry an attachment, so none of them
    // may advertise the composer's drop target. Passing a handler must not
    // turn the affordance back on either.
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        editorOnly
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("edited body")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const section = container.querySelector<HTMLElement>(".composer")!;
    const file = new File(["png"], "dropped.png", { type: "image/png" });
    const dataTransfer = {
      files: [file],
      items: [{ kind: "file", type: file.type }],
      types: ["Files"]
    };

    fireEvent.dragEnter(section, { dataTransfer });
    fireEvent.dragOver(section, { dataTransfer });

    expect(section.dataset.fileDragOver).toBe("false");
    expect(
      container.querySelector(".composer-drop-overlay")?.getAttribute("aria-hidden")
    ).toBe("true");

    fireEvent.drop(section, { dataTransfer });

    expect(onAttachFiles).not.toHaveBeenCalled();
  });

  it("leaves a native drop over an editor-only composer unclaimed (#1904)", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        editorOnly
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("edited body")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const section = placeComposer(container);

    emitNativeFileDrop({ kind: "over", x: 300, y: 550 });
    emitNativeFileDrop({ kind: "drop", x: 300, y: 550 });

    await act(async () => undefined);
    expect(section.dataset.fileDragOver).toBe("false");
    expect(claimNativeDroppedFiles).not.toHaveBeenCalled();
    expect(onAttachFiles).not.toHaveBeenCalled();
  });

  it("swallows an image paste in an editor-only composer without staging it (#1904)", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const { container } = render(
      <Composer
        editorOnly
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("edited body")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const editor = container.querySelector(".composer-inline-editor")!;
    const image = new File(["png"], "pasted.png", { type: "image/png" });

    fireEvent.paste(editor, {
      clipboardData: {
        files: [image],
        items: [{ kind: "file", type: image.type }],
        types: ["Files"],
        getData: () => ""
      }
    });
    // A WebKit clipboard that offers neither files nor text is an image only
    // the native read can see; an editor that cannot attach must not read it.
    fireEvent.paste(editor, {
      clipboardData: {
        files: [],
        items: [],
        types: [],
        getData: () => ""
      }
    });

    await act(async () => undefined);
    expect(onAttachFiles).not.toHaveBeenCalled();
    expect(readClipboardImageFile).not.toHaveBeenCalled();
  });

  it("never advertises a file drop it has no handler for (#1904)", () => {
    // The old default was a no-op handler, which drew the overlay and then
    // discarded the files. A composer without an attach handler has to look
    // like one that cannot take files.
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const section = container.querySelector<HTMLElement>(".composer")!;
    const file = new File(["pdf"], "document.pdf", { type: "application/pdf" });

    fireEvent.dragEnter(section, {
      dataTransfer: {
        files: [file],
        items: [{ kind: "file", type: file.type }],
        types: ["Files"]
      }
    });

    expect(section.dataset.fileDragOver).toBe("false");
  });

  it("ignores non-file drops on the composer surface", () => {
    const onAttachFiles = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onAttachFiles={onAttachFiles}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    fireEvent.drop(container.querySelector(".composer")!, {
      dataTransfer: {
        files: [],
        items: [{ kind: "string", type: "text/plain" }],
        types: ["text/plain"]
      }
    });

    expect(onAttachFiles).not.toHaveBeenCalled();
  });

  it("keeps the live conversion DOM value and selection across parent rerenders", () => {
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document: documentFromText("before"),
      onCancelReply: () => undefined,
      onSend: textSend(vi.fn()),
      onDocumentChange: textChange(vi.fn())
    };
    const { container, rerender } = render(<Composer {...props} />);
    const textarea = container.querySelector(".composer-inline-editor")!;

    fireEvent.compositionStart(textarea);
    changeEditorText(textarea, "日本語変換中" );
    setInlineMentionEditorSelection(textarea as HTMLDivElement, 3, 5);
    rerender(<Composer {...props} document={documentFromText("stale parent draft")} roomName="Renamed room" />);

    expect(textarea.textContent).toBe("日本語変換中");
    expect([inlineMentionEditorSelection(textarea as HTMLDivElement).start, inlineMentionEditorSelection(textarea as HTMLDivElement).end]).toEqual([3, 5]);
  });

  it("writes toolbar markdown replacements to the IME-owned textarea DOM", () => {
    const onValueChange = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(onValueChange)}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;

    changeEditorText(textarea, "world" );
    setInlineMentionEditorSelection(textarea as HTMLDivElement, 0, 5);
    fireEvent.click(screen.getByRole("button", { name: /bold/i }));

    expect(textarea.textContent).toBe("**world**");
    expect(onValueChange).toHaveBeenLastCalledWith("**world**");
  });

  it("keeps the scheduled-send persistence warning alongside a transient notice (#1159)", () => {
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        notice="This command is not available in this composer."
        scheduledSendPersistenceFailed
      />
    );

    // A transient notice must never hide a failure that is still true.
    expect(
      screen.getByText("This command is not available in this composer.")
    ).toBeTruthy();
    expect(
      screen.getByText(
        "Local scheduled-send changes could not be saved; they may not survive restarting the app."
      )
    ).toBeTruthy();
  });

  it("badges the send-later clock with this room's pending reservation count", () => {
    const { container, rerender } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("sendable")}
        scheduledSendCount={3}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        onScheduleSend={() => undefined}
      />
    );

    // The count is part of the accessible name, not only the badge: the badge
    // itself is presentation-only.
    const clock = screen.getByRole("button", {
      name: t("scheduled.sendLaterWithCount", { count: 3 })
    });
    expect(clock.getAttribute("data-count")).toBe("3");
    expect(container.querySelector(".composer-schedule-badge")?.textContent).toBe("3");

    rerender(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("sendable")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        onScheduleSend={() => undefined}
      />
    );

    // An empty queue keeps the plain label and renders no badge.
    expect(screen.getByRole("button", { name: t("scheduled.sendLater") })).toBeTruthy();
    expect(container.querySelector(".composer-schedule-badge")).toBeNull();
    expect(container.querySelector(".composer-schedule-button")?.getAttribute("data-count")).toBeNull();
  });

  it("renders a localized notice for rejected slash commands and hides it without one", () => {
    // Issue #450: recognized-but-unavailable commands (/join, /invite) show a
    // clear localized explanation near the composer instead of appearing inert.
    const { rerender } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        notice="This command is not available in this composer."
      />
    );
    const status = screen.getByRole("status");
    expect(status.textContent).toBe("This command is not available in this composer.");
    rerender(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        notice={null}
      />
    );
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("renders the math mode toggle from props and requests Rust-owned settings updates", () => {
    const onMathModeChange = vi.fn();
    const { rerender } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mathModeEnabled
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onMathModeChange={onMathModeChange}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    // #453: the control is a switch, not an insert-markup button, so it must
    // expose switch semantics and a state a sighted user can read at rest.
    const toggle = screen.getByRole("switch", { name: /math formatting on/i });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(toggle.querySelector(".composer-math-switch-track")).not.toBeNull();
    fireEvent.click(toggle);
    expect(onMathModeChange).toHaveBeenCalledWith(false);

    rerender(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mathModeEnabled={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onMathModeChange={onMathModeChange}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    expect(
      screen.getByRole("switch", { name: /math formatting off/i }).getAttribute("aria-checked")
    ).toBe("false");
  });

  // #2007: setting a reply target is the moment the user wants to type, so the
  // editor of that surface takes focus with the caret after the existing draft.
  describe("reply focus (#2007)", () => {
    const REPLY_TARGET = "$reply-target";

    function renderReplyComposer(draftKey = "!room-a", draft = "draft text") {
      const props = {
        isSending: false,
        roomName: "Direct room",
        draftKey,
        onCancelReply: () => undefined,
        onSend: textSend(() => undefined),
        onDocumentChange: textChange(() => undefined)
      };
      const rendered = render(
        <Composer {...props} composerMode={{ kind: "plain" }} document={documentFromText(draft)} />
      );
      return {
        ...rendered,
        editor: rendered.container.querySelector<HTMLDivElement>(".composer-inline-editor")!,
        rerenderWith(
          overrides: Partial<Parameters<typeof Composer>[0]> & { composerMode: ComposerModeProp }
        ) {
          rendered.rerender(<Composer {...props} document={documentFromText(draft)} {...overrides} />);
        }
      };
    }

    /** Let the focus frame run, so a stolen focus cannot hide behind timing. */
    async function settleFocusFrame() {
      await act(async () => {
        await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
      });
    }

    /** Focus something no composer owns, so the guards are what keeps focus. */
    function focusOutsideComposer() {
      const outside = document.createElement("button");
      document.body.append(outside);
      outside.focus();
      return outside;
    }

    it("focuses the room composer when a reply target is set", async () => {
      const rendered = renderReplyComposer();
      expect(document.activeElement).not.toBe(rendered.editor);

      rendered.rerenderWith({ composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET } });

      await waitFor(() => expect(document.activeElement).toBe(rendered.editor));
    });

    it("refocuses for a different message, and stays put for the same one", async () => {
      const rendered = renderReplyComposer();
      rendered.rerenderWith({ composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET } });
      await waitFor(() => expect(document.activeElement).toBe(rendered.editor));

      const outside = focusOutsideComposer();
      rendered.rerenderWith({
        composerMode: { kind: "reply", in_reply_to_event_id: "$another-target" }
      });
      await waitFor(() => expect(document.activeElement).toBe(rendered.editor));

      // A parent snapshot that names the target already shown is not another
      // Reply, even when it also changes the draft.
      outside.focus();
      rendered.rerenderWith({
        composerMode: { kind: "reply", in_reply_to_event_id: "$another-target" },
        document: documentFromText("draft text plus a snapshot")
      });
      await settleFocusFrame();
      expect(document.activeElement).toBe(outside);
    });

    it("focuses the thread composer when a reply target is set", async () => {
      const props = {
        canEdit: true,
        composerMode: { kind: "plain" } as ComposerModeProp,
        document: documentFromText("thread draft"),
        draftKey: "!room-a:$root-a",
        isSending: false,
        resolveComposerKeyAction: vi.fn(async () => "noop" as const),
        onDocumentChange: textChange(vi.fn()),
        onSend: textSend(vi.fn())
      };
      const { container, rerender } = render(<ThreadComposer {...props} />);
      const editor = container.querySelector<HTMLDivElement>(".composer-inline-editor")!;
      expect(document.activeElement).not.toBe(editor);

      rerender(
        <ThreadComposer
          {...props}
          composerMode={{ kind: "reply", in_reply_to_event_id: REPLY_TARGET }}
        />
      );

      await waitFor(() => expect(document.activeElement).toBe(editor));
    });

    it("moves the mention query to the caret it writes", async () => {
      const onMentionQueryChange = vi.fn();
      const rendered = renderReplyComposer("!room-a", "@al hello");
      rendered.rerenderWith({ composerMode: { kind: "plain" }, onMentionQueryChange });
      setInlineMentionEditorSelection(rendered.editor, 3, 3);
      fireEvent.keyUp(rendered.editor);
      await waitFor(() => expect(onMentionQueryChange).toHaveBeenLastCalledWith("al"));

      rendered.rerenderWith({
        composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET },
        onMentionQueryChange
      });
      await settleFocusFrame();

      // The DOM caret is at the end, so the composer's own selection has to be
      // too, or `acceptActiveMention` would edit the abandoned `@al`.
      expect(inlineMentionEditorSelection(rendered.editor)).toEqual({
        start: "@al hello".length,
        end: "@al hello".length
      });
      await waitFor(() => expect(onMentionQueryChange).toHaveBeenLastCalledWith(null));
    });

    it("leaves the caret alone when the editor already has focus", async () => {
      const rendered = renderReplyComposer();
      rendered.editor.focus();
      setInlineMentionEditorSelection(rendered.editor, 3, 3);

      rendered.rerenderWith({ composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET } });
      await settleFocusFrame();

      // Refocusing would move the caret to the end of the draft the user is in.
      expect(document.activeElement).toBe(rendered.editor);
      expect(inlineMentionEditorSelection(rendered.editor)).toEqual({ start: 3, end: 3 });
    });

    it("does not interrupt an editor that is mid-composition", async () => {
      const rendered = renderReplyComposer();
      const outside = focusOutsideComposer();
      // A real browser ends the composition on blur; keep it live to pin the
      // guard itself, so an interrupted conversion can never be observed.
      fireEvent.compositionStart(rendered.editor);

      rendered.rerenderWith({ composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET } });
      await settleFocusFrame();

      expect(document.activeElement).toBe(outside);
    });

    it("leaves focus where it is when the reply is cancelled", async () => {
      const rendered = renderReplyComposer();
      rendered.rerenderWith({ composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET } });
      await waitFor(() => expect(document.activeElement).toBe(rendered.editor));

      const outside = focusOutsideComposer();
      rendered.rerenderWith({ composerMode: { kind: "plain" } });
      await settleFocusFrame();

      expect(document.activeElement).toBe(outside);
    });

    it("does not take focus for an assistant draft staged through MCP", async () => {
      const rendered = renderReplyComposer();
      const outside = focusOutsideComposer();

      // `draft_message` writes the marker and the reply target in one commit.
      rendered.rerenderWith({
        composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET },
        document: documentFromText("assistant draft"),
        assistantDraft: { client_name: "claude", revision: "1" as ComposerDraftRevision }
      });
      await settleFocusFrame();

      expect(document.activeElement).toBe(outside);
    });

    it("still focuses a Reply the user makes while a staged draft is showing", async () => {
      const rendered = renderReplyComposer();
      rendered.rerenderWith({
        composerMode: { kind: "plain" },
        assistantDraft: { client_name: "claude", revision: "1" as ComposerDraftRevision }
      });
      focusOutsideComposer();

      // The marker stays for the rest of the draft's life, so it cannot veto a
      // later reply the user picks.
      rendered.rerenderWith({
        composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET },
        assistantDraft: { client_name: "claude", revision: "1" as ComposerDraftRevision }
      });

      await waitFor(() => expect(document.activeElement).toBe(rendered.editor));
    });

    it("keeps focus off a draft that changes room with its own reply target", async () => {
      const rendered = renderReplyComposer();
      const outside = focusOutsideComposer();

      // A room switch arrives as one snapshot: the new draft and the reply
      // target that room already had. Neither is a reply the user just clicked.
      rendered.rerenderWith({
        composerMode: { kind: "reply", in_reply_to_event_id: REPLY_TARGET },
        draftKey: "!other-room",
        roomName: "Other room",
        document: documentFromText("other draft")
      });
      await settleFocusFrame();

      expect(document.activeElement).toBe(outside);
    });
  });

  it("gives the thread textarea the same live conversion ownership", () => {
    const props = {
      canEdit: true,
      document: documentFromText("before"),
      draftKey: "!room-a:$root-a",
      isSending: false,
      resolveComposerKeyAction: vi.fn(async () => "noop" as const),
      onDocumentChange: textChange(vi.fn()),
      onSend: textSend(vi.fn())
    };
    const { rerender } = render(<ThreadComposer {...props} />);
    const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;

    fireEvent.compositionStart(textarea);
    changeEditorText(textarea, "日本語変換中" );
    setInlineMentionEditorSelection(textarea as HTMLDivElement, 3, 5);
    rerender(<ThreadComposer {...props} document={documentFromText("stale parent draft")} isSending />);

    expect(textarea.textContent).toBe("日本語変換中");
    expect([inlineMentionEditorSelection(textarea as HTMLDivElement).start, inlineMentionEditorSelection(textarea as HTMLDivElement).end]).toEqual([3, 5]);
  });

  it("reuses the full composer surface for thread formatting, attachments, and key resolution", async () => {
    const onAttachFiles = vi.fn(async (_files: File[]) => undefined);
    const resolveComposerKeyAction = vi.fn(async () => "noop" as const);
    const { container } = render(
      <ThreadComposer
        canEdit
        document={documentFromText("thread body")}
        draftKey="!room-a:$root-a"
        isSending={false}
        resolveComposerKeyAction={resolveComposerKeyAction}
        onAttachFiles={onAttachFiles}
        onDocumentChange={textChange(vi.fn())}
        onSend={textSend(vi.fn())}
      />
    );

    expect(screen.getByRole("button", { name: /bold/i })).not.toBeNull();
    expect(screen.getByRole("button", { name: /italic/i })).not.toBeNull();
    expect(screen.getByRole("button", { name: /link/i })).not.toBeNull();
    expect(screen.getByRole("button", { name: /list/i })).not.toBeNull();
    expect(screen.getByRole("button", { name: /code/i })).not.toBeNull();

    const file = new File(["pdf"], "thread.pdf", { type: "application/pdf" });
    fireEvent.drop(container.querySelector(".composer")!, {
      dataTransfer: {
        files: [file],
        items: [{ kind: "file", type: file.type }],
        types: ["Files"]
      }
    });
    await waitFor(() => expect(onAttachFiles).toHaveBeenCalledWith([file]));

    fireEvent.keyDown(container.querySelector(".composer-inline-editor")!, {
      key: "Enter",
      code: "Enter",
      keyCode: 13
    });
    await waitFor(() =>
      expect(resolveComposerKeyAction).toHaveBeenCalledWith(
        "thread",
        expect.anything(),
        expect.anything()
      )
    );
  });

  it("releases the old thread DOM when the room/root draft key switches", () => {
    vi.useFakeTimers();
    const props = {
      canEdit: true,
      document: documentFromText("thread A draft"),
      draftKey: "!room-a:$root-a",
      isSending: false,
      resolveComposerKeyAction: vi.fn(async () => "noop" as const),
      onDocumentChange: textChange(vi.fn()),
      onSend: textSend(vi.fn())
    };
    const { rerender } = render(<ThreadComposer {...props} />);
    const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;
    fireEvent.compositionStart(textarea);
    changeEditorText(textarea, "private thread A conversion");
    fireEvent.compositionEnd(textarea);
    rerender(
      <ThreadComposer
        {...props}
        draftKey="!room-b:$root-b"
        document={documentFromText("thread B draft")}
      />
    );
    vi.runAllTimers();

    expect(textarea.textContent).toBe("thread B draft");
  });

  it("sends the visible thread DOM draft after a stale parent rerender", () => {
    const onSend = vi.fn();
    const props = {
      canEdit: true,
      document: documentFromText(""),
      draftKey: "!room-a:$root-a",
      isSending: false,
      resolveComposerKeyAction: vi.fn(async () => "send" as const),
      onDocumentChange: textChange(vi.fn()),
      onSend: textSend(onSend)
    };
    const { rerender } = render(<ThreadComposer {...props} />);
    const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;
    fireEvent.compositionStart(textarea);
    changeEditorText(textarea, "visible reply" );
    rerender(<ThreadComposer {...props} document={documentFromText("")} />);
    fireEvent.compositionEnd(textarea);
    fireEvent.click(screen.getByRole("button", { name: /send/i }));

    expect(onSend).toHaveBeenCalledTimes(1);
    expect(onSend).toHaveBeenCalledWith("visible reply");
  });

  it("records privacy-safe button submission diagnostics through callback settlement", async () => {
    const onDiagnosticLogEntry = vi.fn();
    const onSend = vi.fn(async () => undefined);
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Room"
        document={documentFromText("private message content")}
        onCancelReply={() => undefined}
        onDocumentChange={textChange(vi.fn())}
        onSend={textSend(onSend)}
        onDiagnosticLogEntry={onDiagnosticLogEntry}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: /send/i }));

    await waitFor(() => expect(onDiagnosticLogEntry).toHaveBeenCalledTimes(3));
    expect(onDiagnosticLogEntry.mock.calls.map(([entry]) => entry.message)).toEqual([
      expect.stringContaining(
        "stage=attempt surface=main trigger=button can_edit=true is_sending=false ime_composing=false body_length=21-100"
      ),
      "stage=handoff surface=main trigger=button target=text",
      "stage=callback_settled surface=main trigger=button outcome=resolved"
    ]);
    expect(JSON.stringify(onDiagnosticLogEntry.mock.calls)).not.toContain("private message content");
  });

  it("passes the visible thread DOM draft through keyboard send", async () => {
    vi.useFakeTimers();
    const onSend = vi.fn();
    const props = {
      canEdit: true,
      document: documentFromText(""),
      draftKey: "!room-a:$root-a",
      isSending: false,
      resolveComposerKeyAction: vi.fn(async () => "send" as const),
      onDocumentChange: textChange(vi.fn()),
      onSend: textSend(onSend)
    };
    const { rerender } = render(<ThreadComposer {...props} />);
    const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;
    fireEvent.compositionStart(textarea);
    changeEditorText(textarea, "visible keyboard reply" );
    rerender(<ThreadComposer {...props} document={documentFromText("")} />);
    fireEvent.compositionEnd(textarea);
    vi.runAllTimers();
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    await Promise.resolve();

    expect(onSend).toHaveBeenCalledTimes(1);
    expect(onSend).toHaveBeenCalledWith("visible keyboard reply");
  });

  it("discards a stale deferred thread newline after newer DOM input", async () => {
    let resolveAction!: (action: "insertNewline") => void;
    const action = new Promise<"insertNewline">((resolve) => {
      resolveAction = resolve;
    });
    const onDraftChange = vi.fn();
    render(
      <ThreadComposer
        canEdit
        document={documentFromText("captured")}
        draftKey="!room-a:$root-a"
        isSending={false}
        resolveComposerKeyAction={() => action}
        onDocumentChange={textChange(onDraftChange)}
        onSend={textSend(vi.fn())}
      />
    );
    const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;
    setInlineMentionEditorSelection(textarea as HTMLDivElement, 8, 8);
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    changeEditorText(textarea, "newer input" );
    await act(async () => resolveAction("insertNewline"));

    expect(textarea.textContent).toBe("newer input");
    expect(onDraftChange).toHaveBeenCalledTimes(1);
    expect(onDraftChange).toHaveBeenLastCalledWith("newer input");
  });

  it("discards a stale deferred main newline after newer DOM input", async () => {
    let resolveAction!: (action: "insertNewline") => void;
    const action = new Promise<"insertNewline">((resolve) => {
      resolveAction = resolve;
    });
    const onValueChange = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Room"
        document={documentFromText("captured")}
        resolveComposerKeyAction={() => action}
        onCancelReply={() => undefined}
        onSend={textSend(vi.fn())}
        onDocumentChange={textChange(onValueChange)}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;
    setInlineMentionEditorSelection(textarea as HTMLDivElement, 8, 8);
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    changeEditorText(textarea, "newer input" );
    await act(async () => resolveAction("insertNewline"));

    expect(textarea.textContent).toBe("newer input");
    expect(onValueChange).toHaveBeenCalledTimes(1);
    expect(onValueChange).toHaveBeenLastCalledWith("newer input");
  });

  it("sends the main value captured when deferred Enter was pressed", async () => {
    let resolveAction!: (action: "send") => void;
    const action = new Promise<"send">((resolve) => {
      resolveAction = resolve;
    });
    const onSend = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Room"
        document={documentFromText("intent snapshot")}
        resolveComposerKeyAction={() => action}
        onCancelReply={() => undefined}
        onSend={textSend(onSend)}
        onDocumentChange={textChange(vi.fn())}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    changeEditorText(textarea, "later input" );
    await act(async () => resolveAction("send"));

    expect(onSend).toHaveBeenCalledWith("intent snapshot");
  });

  it.each([
    { initial: "", visible: "visible", sendEnabled: true },
    { initial: "stale local", visible: "", sendEnabled: false }
  ])("derives main send_enabled from the intent snapshot", async ({ initial, visible, sendEnabled }) => {
    const resolveComposerKeyAction = vi.fn(async () => "noop" as const);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Room"
        document={documentFromText(initial)}
        resolveComposerKeyAction={resolveComposerKeyAction}
        onCancelReply={() => undefined}
        onSend={textSend(vi.fn())}
        onDocumentChange={textChange(vi.fn())}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;
    changeEditorText(textarea, visible);
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    await Promise.resolve();

    expect(resolveComposerKeyAction).toHaveBeenCalledWith(
      "main",
      expect.anything(),
      expect.objectContaining({ send_enabled: sendEnabled })
    );
  });

  it.each(["insertNewline", "send"] as const)(
    "discards deferred %s after the thread composer unmounts",
    async (resolvedAction) => {
      let resolveAction!: (action: typeof resolvedAction) => void;
      const action = new Promise<typeof resolvedAction>((resolve) => {
        resolveAction = resolve;
      });
      const onDraftChange = vi.fn();
      const onSend = vi.fn();
      const { unmount } = render(
        <ThreadComposer
          canEdit
          document={documentFromText("captured")}
          draftKey="!room-a:$root-a"
          isSending={false}
          resolveComposerKeyAction={() => action}
          onDocumentChange={textChange(onDraftChange)}
          onSend={textSend(onSend)}
        />
      );
      const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;
      fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
      unmount();
      await act(async () => resolveAction(resolvedAction));

      expect(onDraftChange).not.toHaveBeenCalled();
      expect(onSend).not.toHaveBeenCalled();
    }
  );

  it("discards deferred reply cancel after the main composer unmounts", async () => {
    let resolveAction!: (action: "cancel") => void;
    const action = new Promise<"cancel">((resolve) => {
      resolveAction = resolve;
    });
    const onCancelReply = vi.fn();
    const { container, unmount } = render(
      <Composer
        composerMode={{ kind: "reply", in_reply_to_event_id: "$reply" }}
        isSending={false}
        roomName="Room"
        document={documentFromText("draft")}
        resolveComposerKeyAction={() => action}
        onCancelReply={onCancelReply}
        onSend={textSend(vi.fn())}
        onDocumentChange={textChange(vi.fn())}
      />
    );
    fireEvent.keyDown(container.querySelector(".composer-inline-editor")!, {
      key: "Escape",
      code: "Escape",
      keyCode: 27
    });
    unmount();
    await act(async () => resolveAction("cancel"));

    expect(onCancelReply).not.toHaveBeenCalled();
  });

  it("discards deferred autocomplete acceptance after newer input", async () => {
    let resolveAction!: (action: "acceptAutocomplete") => void;
    const action = new Promise<"acceptAutocomplete">((resolve) => {
      resolveAction = resolve;
    });
    const onValueChange = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={[mentionCandidates[2]!]}
        roomName="Room"
        document={documentFromText("@a")}
        resolveComposerKeyAction={() => action}
        onCancelReply={() => undefined}
        onSend={textSend(vi.fn())}
        onDocumentChange={textChange(onValueChange)}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;
    setInlineMentionEditorSelection(textarea as HTMLDivElement, 2, 2);
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    changeEditorText(textarea, "newer input" );
    await act(async () => resolveAction("acceptAutocomplete"));

    expect(textarea.textContent).toBe("newer input");
    expect(onValueChange).toHaveBeenCalledTimes(1);
  });

  it("sends the thread value captured when deferred Enter was pressed", async () => {
    let resolveAction!: (action: "send") => void;
    const action = new Promise<"send">((resolve) => {
      resolveAction = resolve;
    });
    const onSend = vi.fn();
    render(
      <ThreadComposer
        canEdit
        document={documentFromText("intent snapshot")}
        draftKey="!room-a:$root-a"
        isSending={false}
        resolveComposerKeyAction={() => action}
        onDocumentChange={textChange(vi.fn())}
        onSend={textSend(onSend)}
      />
    );
    const textarea = screen.getByRole("textbox", { name: /thread/i }) as HTMLDivElement;
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    changeEditorText(textarea, "later input" );
    await act(async () => resolveAction("send"));

    expect(onSend).toHaveBeenCalledWith("intent snapshot");
  });

  it("does not submit while an IME composition is being confirmed with Enter", async () => {
    const onSend = vi.fn();
    const resolveComposerKeyAction = vi.fn(async () => "send" as const);

    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("日本語")}
        resolveComposerKeyAction={resolveComposerKeyAction}
        onCancelReply={() => undefined}
        onSend={textSend(onSend)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    const textarea = container.querySelector(".composer-inline-editor");
    expect(textarea).not.toBeNull();

    fireEvent.compositionStart(textarea!);
    fireEvent.keyDown(textarea!, {
      key: "Enter",
      code: "Enter",
      keyCode: 13
    });

    await Promise.resolve();

    expect(onSend).not.toHaveBeenCalled();
    expect(resolveComposerKeyAction).not.toHaveBeenCalled();
  });

  it("does not let composition A's deferred end clear composition B", async () => {
    vi.useFakeTimers();
    const onSend = vi.fn();
    const resolveComposerKeyAction = vi.fn(async () => "send" as const);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("日本語")}
        resolveComposerKeyAction={resolveComposerKeyAction}
        onCancelReply={() => undefined}
        onSend={textSend(onSend)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;

    fireEvent.compositionStart(textarea);
    fireEvent.compositionEnd(textarea);
    fireEvent.compositionStart(textarea);
    vi.runAllTimers();
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    await Promise.resolve();

    expect(resolveComposerKeyAction).not.toHaveBeenCalled();
    expect(onSend).not.toHaveBeenCalled();
  });

  it("resolves one main key intent for rapid Enter presses", async () => {
    let resolveAction!: (action: "send") => void;
    const action = new Promise<"send">((resolve) => {
      resolveAction = resolve;
    });
    const resolveComposerKeyAction = vi.fn(() => action);
    const onSend = vi.fn();
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Room"
        document={documentFromText("once")}
        resolveComposerKeyAction={resolveComposerKeyAction}
        onCancelReply={() => undefined}
        onSend={textSend(onSend)}
        onDocumentChange={textChange(vi.fn())}
      />
    );
    const textarea = container.querySelector(".composer-inline-editor")!;
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    expect(resolveComposerKeyAction).toHaveBeenCalledTimes(1);
    await act(async () => resolveAction("send"));
    expect(onSend).toHaveBeenCalledTimes(1);
  });

  it("finishes old DOM ownership and syncs a switched draft exactly once", async () => {
    vi.useFakeTimers();
    const onSend = vi.fn();
    const onValueChange = vi.fn();
    const resolveComposerKeyAction = vi.fn(async () => "send" as const);
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Room A",
      document: documentFromText("old draft"),
      draftKey: "room-a",
      resolveComposerKeyAction,
      onCancelReply: () => undefined,
      onSend: textSend(onSend),
      onDocumentChange: textChange(onValueChange)
    };
    const { container, rerender } = render(<Composer {...props} />);
    const textarea = container.querySelector(".composer-inline-editor")!;
    fireEvent.compositionStart(textarea);
    changeEditorText(textarea, "旧変換中" );
    fireEvent.compositionEnd(textarea);

    rerender(
      <Composer
        {...props}
        draftKey="room-b"
        roomName="Room B"
        document={documentFromText("new room draft")}
      />
    );

    expect(textarea.textContent).toBe("new room draft");
    expect([inlineMentionEditorSelection(textarea as HTMLDivElement).start, inlineMentionEditorSelection(textarea as HTMLDivElement).end]).toEqual([14, 14]);
    expect(onValueChange).toHaveBeenCalledTimes(1);

    vi.runAllTimers();
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter", keyCode: 13 });
    await Promise.resolve();
    expect(resolveComposerKeyAction).toHaveBeenCalledTimes(1);
    expect(onSend).toHaveBeenCalledTimes(1);
    expect(onValueChange).toHaveBeenCalledTimes(1);
  });

  it("keeps typed text local and sends it before parent state catches up", () => {
    const onSend = vi.fn();
    const onValueChange = vi.fn();

    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(onSend)}
        onDocumentChange={textChange(onValueChange)}
      />
    );

    const textarea = container.querySelector(".composer-inline-editor");
    expect(textarea).not.toBeNull();
    changeEditorText(textarea!, "pasted text that should appear immediately" );

    expect(textarea!.textContent).toBe("pasted text that should appear immediately");
    expect(onValueChange).toHaveBeenCalledWith("pasted text that should appear immediately");

    fireEvent.click(screen.getByLabelText("Send"));

    expect(onSend).toHaveBeenCalledWith("pasted text that should appear immediately");
  });

  it("accepts a suggestion as the only inline mention entity without a duplicate pill", () => {
    const onDocumentChange = vi.fn();
    function Harness() {
      const [document, setDocument] = useState<ComposerDocument>(documentFromText("@a"));
      return (
        <Composer
          composerMode={{ kind: "plain" }}
          document={document}
          isSending={false}
          mentionCandidates={[mentionCandidates[0]!]}
          roomName="Direct room"
          onCancelReply={() => undefined}
          onDocumentChange={(next) => {
            setDocument(next);
            onDocumentChange(next);
          }}
          onSend={textSend(() => undefined)}
        />
      );
    }
    const { container } = render(<Harness />);

    fireEvent.click(screen.getByRole("option", { name: /Alice/ }));

    expect(onDocumentChange.mock.lastCall?.[0].inlines).toMatchObject([
      {
        kind: "mention",
        target: { kind: "user", user_id: "@alice:example.invalid" },
        display_label: "Alice"
      },
      { kind: "text", text: " " }
    ]);
    expect(container.querySelector(".composer-inline-mention")?.textContent).toBe("@Alice");
    expect(container.querySelector(".composer-mention-pills")).toBeNull();
  });

  it("uses the guarded main-surface Tab seam and semantic footer order", () => {
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        preferSendOnForwardTab
        roomName="Direct room"
        document={documentFromText("sendable")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        onScheduleSend={() => undefined}
        onStartPoll={async () => undefined}
      />
    );
    const editor = screen.getByRole("textbox", { name: "Message composer" });
    const send = screen.getByRole("button", { name: "Send" });
    const controls = container.querySelector(".composer-footer-controls");
    const fileInput = screen.getByLabelText("Attach file input");
    expect(controls).not.toBeNull();
    expect(send.compareDocumentPosition(controls!) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
    expect(fileInput.tabIndex).toBe(-1);
    expect(
      Array.from(controls!.querySelectorAll("button")).map((button) =>
        button.getAttribute("aria-label")
      )
    ).toEqual(["Attach file", "Mention", "Emoji", "Send later", "More actions"]);

    editor.focus();
    const forwardTab = new KeyboardEvent("keydown", {
      key: "Tab",
      bubbles: true,
      cancelable: true
    });
    editor.dispatchEvent(forwardTab);
    expect(forwardTab.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(send);

    for (const init of [
      { shiftKey: true },
      { ctrlKey: true },
      { altKey: true },
      { metaKey: true },
      { isComposing: true }
    ]) {
      editor.focus();
      const event = new KeyboardEvent("keydown", {
        key: "Tab",
        bubbles: true,
        cancelable: true,
        ...init
      });
      editor.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(false);
      expect(document.activeElement).toBe(editor);
    }
  });

  it("keeps a thread surface on default order even if the main-only preference is passed", () => {
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        preferSendOnForwardTab
        surface="thread"
        roomName="Direct room"
        document={documentFromText("sendable")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const send = screen.getByRole("button", { name: "Send" });
    const controls = container.querySelector(".composer-footer-controls");
    expect(controls).not.toBeNull();
    expect(controls!.compareDocumentPosition(send) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
    expect(screen.getByLabelText("Attach file input").tabIndex).toBe(0);
  });

  it("leaves Tab native when the preferred main Send button is disabled", () => {
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        preferSendOnForwardTab
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
    const editor = screen.getByRole("textbox", { name: "Message composer" });
    editor.focus();
    const event = new KeyboardEvent("keydown", {
      key: "Tab",
      bubbles: true,
      cancelable: true
    });
    editor.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(editor);
    expect(screen.getByRole("button", { name: "Send" }).hasAttribute("disabled")).toBe(true);
  });

  it("moves the active mention row with arrows and accepts it with Tab", () => {
    const onDocumentChange = vi.fn();

    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={mentionCandidates}
        preferSendOnForwardTab
        roomName="Direct room"
        document={documentFromText("@")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={onDocumentChange}
      />
    );

    const editor = container.querySelector(".composer-inline-editor");
    expect(editor).not.toBeNull();

    fireEvent.keyDown(editor!, { key: "ArrowDown", code: "ArrowDown" });
    expect(
      screen.getByRole("option", { name: "Bob @bob:example.invalid" }).getAttribute("aria-selected")
    ).toBe("true");

    fireEvent.keyDown(editor!, { key: "Tab", code: "Tab" });

    expect(document.activeElement).not.toBe(screen.getByRole("button", { name: "Send" }));
    expect(onDocumentChange.mock.lastCall?.[0].inlines).toMatchObject([
      {
        kind: "mention",
        target: {
          kind: "user",
          user_id: "@bob:example.invalid",
          display_label: "Bob"
        }
      },
      { kind: "text", text: " " }
    ]);
  });

  it("requests Rust-owned mention results and renders their canonical order without local filtering", () => {
    const onMentionQueryChange = vi.fn();
    const orderedCandidates = [
      mentionCandidates[1]!,
      mentionCandidates[0]!
    ];
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={orderedCandidates}
        roomName="Direct room"
        document={documentFromText("@alice")}
        onCancelReply={() => undefined}
        onMentionQueryChange={onMentionQueryChange}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    expect(onMentionQueryChange).toHaveBeenCalledWith("alice");
    expect(
      screen.getAllByRole("option").map((option) => option.getAttribute("data-mention-key"))
    ).toEqual(orderedCandidates.map((candidate) => candidate.key));
    expect(container.querySelector(".composer-autocomplete-loading")).toBeNull();
  });

  it.each(["en", "ja"] as const)("marks invited suggestions in %s and inserts the same identity-bearing mention", (locale) => {
    setActiveLocaleProfile(locale);
    const onDocumentChange = vi.fn();
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={[
          { ...mentionCandidates[0]!, membership: "invited" },
          { ...mentionCandidates[1]!, membership: "joined" }
        ]}
        roomName="Synthetic room"
        document={documentFromText("@")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={onDocumentChange}
      />
    );
    const options = screen.getAllByRole("option");
    expect(within(options[0]!).getByText(t("people.membershipInvited"))).toBeTruthy();
    expect(within(options[1]!).queryByText(t("people.membershipInvited"))).toBeNull();
    fireEvent.click(options[0]!);
    expect(onDocumentChange.mock.calls.at(-1)?.[0].inlines).toContainEqual({
      kind: "mention",
      target: mentionCandidates[0]!.target,
      display_label: "Alice"
    });
  });

  it("keeps known partial mention candidates visible with a loading state", () => {
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={[mentionCandidates[0]!]}
        mentionCandidatesLoading
        roomName="Direct room"
        document={documentFromText("@")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    expect(screen.getByRole("option")).toBeTruthy();
    expect(screen.getByText("Loading people…")).toBeTruthy();
  });

  it("closes mention suggestions on Escape until the query changes", async () => {
    const resolveComposerKeyAction = vi.fn(async () => "closeAutocomplete" as const);
    const { container } = render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={mentionCandidates}
        roomName="Direct room"
        document={documentFromText("@a")}
        resolveComposerKeyAction={resolveComposerKeyAction}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    const textarea = container.querySelector(".composer-inline-editor");
    expect(textarea).not.toBeNull();
    expect(screen.getByRole("listbox", { name: "Mention suggestions" })).toBeTruthy();

    fireEvent.keyDown(textarea!, { key: "Escape", code: "Escape" });
    await waitFor(() =>
      expect(screen.queryByRole("listbox", { name: "Mention suggestions" })).toBeNull()
    );

    changeEditorText(textarea!, "@al" );
    expect(screen.getByRole("listbox", { name: "Mention suggestions" })).toBeTruthy();
  });

  it("renders users and room notification as sectioned mention suggestions", () => {
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={[mentionCandidates[2]!]}
        roomName="Direct room"
        document={documentFromText("@room")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );

    expect(screen.getByText("Room Notification")).toBeTruthy();
    expect(
      screen.getByRole("option", { name: "@room Notify the whole room" }).getAttribute("aria-selected")
    ).toBe("true");
  });

  describe("inline edit emoji surface (#498)", () => {
    beforeEach(() => {
      // The picker persists recent emojis to localStorage; keep each test's
      // picker grid deterministic.
      localStorage.removeItem("koushi-recent-emojis");
    });

    afterEach(() => {
      localStorage.removeItem("koushi-recent-emojis");
    });

    function renderEditComposer(onDocumentChange = vi.fn(), draftKey = "edit:a") {
      const rendered = render(
        <Composer
          editorOnly
          surface="edit"
          composerMode={{ kind: "plain" }}
          isSending={false}
          roomName=""
          document={documentFromText("Hello world")}
          draftKey={draftKey}
          onCancel={() => undefined}
          onCancelReply={() => undefined}
          onSend={textSend(() => undefined)}
          onDocumentChange={onDocumentChange}
        />
      );
      const editor = rendered.container.querySelector(".composer-inline-editor") as HTMLDivElement;
      return { ...rendered, editor, onDocumentChange };
    }

    it("exposes the shared emoji picker on the edit surface without edit-inappropriate controls", () => {
      const { container } = renderEditComposer();

      const emojiButton = screen.getByRole("button", { name: "Emoji" });
      expect(emojiButton).toBeTruthy();
      expect(emojiButton.getAttribute("aria-haspopup")).toBe("dialog");
      expect(emojiButton.getAttribute("aria-expanded")).toBe("false");
      expect(container.querySelector(".composer-edit-aux")).not.toBeNull();
      // Attachment, scheduled-send, and send controls stay out of edits.
      expect(screen.queryByRole("button", { name: "Attach file" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
    });

    it("inserts a selected emoji at the caret in one mutation, closes the picker, and restores editor focus", async () => {
      const { editor, onDocumentChange } = renderEditComposer();
      changeEditorText(editor, "Hello world");
      // Caret after "Hello " (position 6).
      setInlineMentionEditorSelection(editor, 6, 6);

      const emojiButton = screen.getByRole("button", { name: "Emoji" });
      fireEvent.click(emojiButton);
      expect(emojiButton.getAttribute("aria-expanded")).toBe("true");
      // The picker is an on-demand chunk (#1035): it appears after it loads.
      const picker = await screen.findByRole("dialog", { name: "Emoji" });
      fireEvent.click(within(picker).getAllByRole("button", { name: /grinning face$/i })[0]!);

      const nextDocument = onDocumentChange.mock.lastCall?.[0] as ComposerDocument;
      expect(plainBodyFromDocument(nextDocument)).toBe("Hello 😀world");
      expect(screen.queryByRole("dialog", { name: "Emoji" })).toBeNull();
      await waitFor(() => expect(document.activeElement).toBe(editor));
    });

    it("replaces a selected range with the chosen emoji", async () => {
      const { editor, onDocumentChange } = renderEditComposer();
      changeEditorText(editor, "Hello world");
      // Select "world" (6..11).
      setInlineMentionEditorSelection(editor, 6, 11);

      fireEvent.click(screen.getByRole("button", { name: "Emoji" }));
      const picker = await screen.findByRole("dialog", { name: "Emoji" });
      fireEvent.click(within(picker).getAllByRole("button", { name: /grinning face$/i })[0]!);

      const document = onDocumentChange.mock.lastCall?.[0] as ComposerDocument;
      expect(plainBodyFromDocument(document)).toBe("Hello 😀");
    });

    it("focuses the lazily loaded picker search, and Escape closes it back to the trigger", async () => {
      renderEditComposer();
      const emojiButton = screen.getByRole("button", { name: "Emoji" });
      emojiButton.focus();
      fireEvent.click(emojiButton);

      const picker = await screen.findByRole("dialog", { name: "Emoji" });
      const search = within(picker).getByRole("searchbox");
      await waitFor(() => expect(document.activeElement).toBe(search));

      fireEvent.keyDown(search, { key: "Escape" });
      expect(screen.queryByRole("dialog", { name: "Emoji" })).toBeNull();
      expect(emojiButton.getAttribute("aria-expanded")).toBe("false");
      expect(document.activeElement).toBe(emojiButton);
    });

    it("never reuses a selection captured for a previous draft after the draft key changes", async () => {
      const onDocumentChange = vi.fn();
      const { container, rerender } = renderEditComposer(onDocumentChange, "edit:a");
      const editor = container.querySelector(".composer-inline-editor") as HTMLDivElement;
      changeEditorText(editor, "old body");
      setInlineMentionEditorSelection(editor, 4, 4);
      fireEvent.click(screen.getByRole("button", { name: "Emoji" }));

      // The same composer is reused for a different edit target while the
      // picker is still open; the old selection must not apply to the new
      // draft.
      rerender(
        <Composer
          editorOnly
          surface="edit"
          composerMode={{ kind: "plain" }}
          isSending={false}
          roomName=""
          document={documentFromText("new body")}
          draftKey="edit:b"
          onCancel={() => undefined}
          onCancelReply={() => undefined}
          onSend={textSend(() => undefined)}
          onDocumentChange={onDocumentChange}
        />
      );
      const newEditor = container.querySelector(".composer-inline-editor") as HTMLDivElement;
      changeEditorText(newEditor, "new body");
      // Caret at the end of the new draft.
      setInlineMentionEditorSelection(newEditor, 8, 8);
      fireEvent.click(
        within(await screen.findByRole("dialog", { name: "Emoji" })).getAllByRole("button", {
          name: /grinning face$/i
        })[0]!
      );

      const document = onDocumentChange.mock.lastCall?.[0] as ComposerDocument;
      expect(plainBodyFromDocument(document)).toBe("new body😀");
    });
  });

  describe("unified send key for staged attachments (#send-key-unification)", () => {
    function renderComposerWithResolver(
      resolver: ResolveComposerKeyAction,
      overrides: {
        stagedUploadsReady?: boolean;
        hasStagedUploads?: boolean;
        document?: ComposerDocument;
      } = {}
    ) {
      const onSendSpy = vi.fn();
      const onSend = textSend(onSendSpy);
      const onSendStagedUploads = vi.fn();
      const rendered = render(
        <Composer
          composerMode={{ kind: "plain" }}
          isSending={false}
          hasStagedUploads={overrides.hasStagedUploads ?? Boolean(overrides.stagedUploadsReady)}
          stagedUploadsReady={overrides.stagedUploadsReady ?? false}
          roomName="Direct room"
          document={overrides.document ?? documentFromText("")}
          onCancelReply={() => undefined}
          resolveComposerKeyAction={resolver}
          onSend={onSend}
          onSendStagedUploads={onSendStagedUploads}
          onDocumentChange={textChange(vi.fn())}
        />
      );
      const editor = rendered.container.querySelector(".composer-inline-editor");
      return { ...rendered, editor: editor as HTMLDivElement, onSend: onSendSpy, onSendStagedUploads };
    }

    it("routes the send shortcut to the staged-attachment send when uploads are ready", async () => {
      const resolver = vi.fn(async (_s: unknown, _e: unknown, options: ComposerResolverOptions) =>
        options.send_enabled ? ("send" as const) : ("noop" as const)
      );
      const { editor, onSend, onSendStagedUploads } = renderComposerWithResolver(resolver, {
        stagedUploadsReady: true,
        document: documentFromText("")
      });

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13 });

      await waitFor(() => expect(onSendStagedUploads).toHaveBeenCalledTimes(1));
      expect(onSend).not.toHaveBeenCalled();
      expect(resolver).toHaveBeenCalledWith(
        "main",
        expect.anything(),
        expect.objectContaining({ send_enabled: true })
      );
    });

    it("routes the send shortcut to the normal send when there are no staged uploads", async () => {
      const resolver = vi.fn(async (_s: unknown, _e: unknown, options: ComposerResolverOptions) =>
        options.send_enabled ? ("send" as const) : ("noop" as const)
      );
      const { editor, onSend, onSendStagedUploads } = renderComposerWithResolver(resolver, {
        stagedUploadsReady: false,
        document: documentFromText("hello")
      });

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13 });

      await waitFor(() => expect(onSend).toHaveBeenCalledTimes(1));
      expect(onSendStagedUploads).not.toHaveBeenCalled();
    });

    it("keeps the send shortcut disabled for uploads that are not ready", async () => {
      const resolver = vi.fn(async (_s: unknown, _e: unknown, options: ComposerResolverOptions) =>
        options.send_enabled ? ("send" as const) : ("noop" as const)
      );
      const { editor, onSend, onSendStagedUploads } = renderComposerWithResolver(resolver, {
        stagedUploadsReady: false,
        hasStagedUploads: true,
        document: documentFromText("")
      });

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13 });

      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(onSend).not.toHaveBeenCalled();
      expect(onSendStagedUploads).not.toHaveBeenCalled();
      expect(resolver).toHaveBeenCalledWith(
        "main",
        expect.anything(),
        expect.objectContaining({ send_enabled: false })
      );
    });

    it("still inserts a newline on Shift+Enter with staged uploads", async () => {
      const resolver = vi.fn(async () => "insertNewline" as const);
      const { container, editor, onSend, onSendStagedUploads } = renderComposerWithResolver(
        resolver,
        {
          stagedUploadsReady: true,
          document: documentFromText("line one")
        }
      );

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13, shiftKey: true });

      await waitFor(() =>
        expect(container.querySelector(".composer-inline-editor")?.textContent).toBe("line one\n")
      );
      expect(onSend).not.toHaveBeenCalled();
      expect(onSendStagedUploads).not.toHaveBeenCalled();
    });

    it("gives a non-empty composer body normal-send precedence over staged uploads", async () => {
      const resolver = vi.fn(async (_s: unknown, _e: unknown, options: ComposerResolverOptions) =>
        options.send_enabled ? ("send" as const) : ("noop" as const)
      );
      const { editor, onSend, onSendStagedUploads } = renderComposerWithResolver(resolver, {
        stagedUploadsReady: true,
        document: documentFromText("typed message")
      });

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13 });

      await waitFor(() => expect(onSend).toHaveBeenCalledTimes(1));
      expect(onSendStagedUploads).not.toHaveBeenCalled();
    });

    it("does not route to the staged send when text was typed during key resolution", async () => {
      let resolveAction!: (action: ComposerResolvedAction) => void;
      const resolver = vi.fn(
        () =>
          new Promise<ComposerResolvedAction>((resolve) => {
            resolveAction = resolve;
          })
      );
      const { editor, onSend, onSendStagedUploads } = renderComposerWithResolver(resolver, {
        stagedUploadsReady: true,
        document: documentFromText("")
      });

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13 });
      // Text lands while the resolver is still pending.
      changeEditorText(editor, "typed during resolution");
      await act(async () => {
        resolveAction("send");
      });

      // The stale empty-body routing must not fire the staged send (which
      // would clear the freshly typed draft), nor send the captured empty doc.
      expect(onSendStagedUploads).not.toHaveBeenCalled();
      expect(onSend).not.toHaveBeenCalled();
    });

    it("keeps staged readiness out of send_enabled when no staged-send callback exists", async () => {
      const resolver = vi.fn(async (_s: unknown, _e: unknown, options: ComposerResolverOptions) =>
        options.send_enabled ? ("send" as const) : ("noop" as const)
      );
      const onSendSpy = vi.fn();
      const rendered = render(
        <Composer
          composerMode={{ kind: "plain" }}
          isSending={false}
          hasStagedUploads
          stagedUploadsReady
          roomName="Direct room"
          document={documentFromText("")}
          onCancelReply={() => undefined}
          resolveComposerKeyAction={resolver}
          onSend={textSend(onSendSpy)}
          onDocumentChange={textChange(vi.fn())}
        />
      );
      const editor = rendered.container.querySelector(".composer-inline-editor") as HTMLDivElement;

      fireEvent.keyDown(editor, { key: "Enter", code: "Enter", keyCode: 13 });

      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(onSendSpy).not.toHaveBeenCalled();
      expect(resolver).toHaveBeenCalledWith(
        "main",
        expect.anything(),
        expect.objectContaining({ send_enabled: false })
      );
    });
  });

  describe("mention autocomplete keyboard visibility (#480)", () => {
    const manyCandidates: MentionCandidate[] = Array.from({ length: 20 }, (_, index) => ({
      key: `@user-${index}:example.invalid`,
      label: `User ${index}`,
      target: {
        kind: "user" as const,
        user_id: `@user-${index}:example.invalid`,
        display_label: `User ${index}`
      }
    }));

    // Simulate a 100px-tall popup whose options are 40px tall (20 options
    // overflow it). Option rects move up as the popup scrolls, mirroring real
    // layout, so the scrollTop values converge like a real browser's.
    function mockOverflowingPopup(container: HTMLElement) {
      const popup = container.querySelector<HTMLElement>(".composer-autocomplete");
      if (!popup) {
        throw new Error("mention autocomplete popup not rendered");
      }
      const optionHeight = 40;
      const popupHeight = 100;
      Object.defineProperty(popup, "clientHeight", { value: popupHeight, configurable: true });
      popup.getBoundingClientRect = () =>
        ({
          top: 0,
          bottom: popupHeight,
          height: popupHeight
        }) as DOMRect;
      popup.querySelectorAll(".composer-autocomplete-option").forEach((option) => {
        const element = option as HTMLElement;
        // Read the live id: React reuses option nodes across candidate
        // refreshes, so the flat index must be resolved at call time.
        element.getBoundingClientRect = () => {
          const index = Number(element.id.split("-option-").at(-1));
          return {
            top: index * optionHeight - popup.scrollTop,
            height: optionHeight
          } as DOMRect;
        };
      });
      return popup;
    }

    function renderComposerWithMentions(
      surface: "main" | "thread" | "edit",
      candidates = manyCandidates
    ) {
      const rendered = render(
        <Composer
          surface={surface}
          composerMode={{ kind: "plain" }}
          isSending={false}
          mentionCandidates={candidates}
          roomName="Direct room"
          document={documentFromText("@")}
          onCancelReply={() => undefined}
          onSend={textSend(() => undefined)}
          onDocumentChange={textChange(() => undefined)}
        />
      );
      const editor = rendered.container.querySelector(".composer-inline-editor");
      if (!editor) {
        throw new Error("composer editor not rendered");
      }
      return { ...rendered, editor };
    }

    function activeOptionVisible(popup: HTMLElement): boolean {
      const active = popup.querySelector<HTMLElement>('[aria-selected="true"]');
      if (!active) {
        return false;
      }
      const popupRect = popup.getBoundingClientRect();
      const optionRect = active.getBoundingClientRect();
      const optionTop = optionRect.top - popupRect.top + popup.scrollTop;
      const optionBottom = optionTop + optionRect.height;
      return optionTop >= popup.scrollTop - 1 && optionBottom <= popup.scrollTop + popup.clientHeight + 1;
    }

    it.each(["main", "thread", "edit"] as const)(
      "scrolls the %s composer popup to keep the active option visible",
      (surface) => {
        // jsdom omits scrollIntoView; install a stub so a regression that
        // scrolls the outer page fails this spy instead of throwing.
        if (typeof Element.prototype.scrollIntoView !== "function") {
          Element.prototype.scrollIntoView = () => undefined;
        }
        const scrollIntoView = vi.spyOn(Element.prototype, "scrollIntoView");
        const { container, editor } = renderComposerWithMentions(surface);
        const popup = mockOverflowingPopup(container);
        expect(popup.scrollTop).toBe(0);

        // Arrow Down across the lower edge: index 3's option (top 120, bottom
        // 160) cannot fit in the 100px popup, so the popup scrolls to 60.
        for (let step = 0; step < 3; step += 1) {
          fireEvent.keyDown(editor, { key: "ArrowDown", code: "ArrowDown" });
        }
        expect(popup.scrollTop).toBe(60);
        expect(activeOptionVisible(popup)).toBe(true);
        expect(scrollIntoView).not.toHaveBeenCalled();

        // Arrow Down to the last option pins the popup at its maximum scroll.
        for (let step = 0; step < 16; step += 1) {
          fireEvent.keyDown(editor, { key: "ArrowDown", code: "ArrowDown" });
        }
        expect(popup.scrollTop).toBe(700);

        // Wraparound from last back to first scrolls back to the top.
        fireEvent.keyDown(editor, { key: "ArrowDown", code: "ArrowDown" });
        expect(popup.scrollTop).toBe(0);

        // Wraparound from first up to last scrolls to the bottom again.
        fireEvent.keyDown(editor, { key: "ArrowUp", code: "ArrowUp" });
        expect(popup.scrollTop).toBe(700);
        expect(activeOptionVisible(popup)).toBe(true);
        expect(scrollIntoView).not.toHaveBeenCalled();
      }
    );

    it("keeps the active option visible when candidates are refreshed", () => {
      const { container, editor, rerender } = renderComposerWithMentions("main");
      const popup = mockOverflowingPopup(container);
      for (let step = 0; step < 3; step += 1) {
        fireEvent.keyDown(editor, { key: "ArrowDown", code: "ArrowDown" });
      }
      expect(activeOptionVisible(popup)).toBe(true);

      // A refreshed candidate list replaces the options; the active index is
      // clamped and the popup keeps the resulting active option visible.
      const refreshed = manyCandidates.slice(2, 8);
      rerender(
        <Composer
          surface="main"
          composerMode={{ kind: "plain" }}
          isSending={false}
          mentionCandidates={refreshed}
          roomName="Direct room"
          document={documentFromText("@")}
          onCancelReply={() => undefined}
          onSend={textSend(() => undefined)}
          onDocumentChange={textChange(() => undefined)}
        />
      );
      const refreshedPopup = mockOverflowingPopup(container);
      expect(activeOptionVisible(refreshedPopup)).toBe(true);
    });
  });
});

// #1368: the mention listbox renders without a backdrop, so a press outside the
// composer must dismiss it instead of leaving it over the timeline.
describe("mention autocomplete dismissal", () => {
  const candidates: MentionCandidate[] = [
    {
      key: "@alice:example.invalid",
      label: "Alice",
      target: { kind: "user", user_id: "@alice:example.invalid", display_label: "Alice" }
    }
  ];

  function renderComposer() {
    return render(
      <Composer
        surface="main"
        composerMode={{ kind: "plain" }}
        isSending={false}
        mentionCandidates={candidates}
        roomName="Direct room"
        document={documentFromText("@a")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
      />
    );
  }

  it("dismisses mention suggestions on a press outside the composer", () => {
    const { container } = renderComposer();
    expect(container.querySelector(".composer-autocomplete")).not.toBeNull();

    fireEvent.pointerDown(document.body);

    expect(container.querySelector(".composer-autocomplete")).toBeNull();
  });

  it("offers the same query again when the editor is focused again", () => {
    const { container } = renderComposer();

    fireEvent.pointerDown(document.body);
    expect(container.querySelector(".composer-autocomplete")).toBeNull();

    fireEvent.focus(container.querySelector(".composer-inline-editor")!);

    expect(container.querySelector(".composer-autocomplete")).not.toBeNull();
  });

  it("keeps mention suggestions while the press stays inside the composer", () => {
    const { container } = renderComposer();
    const composer = container.querySelector(".composer")!;

    fireEvent.pointerDown(composer);
    fireEvent.pointerDown(container.querySelector(".composer-inline-editor")!);

    expect(container.querySelector(".composer-autocomplete")).not.toBeNull();
  });
});

// #1949: Cmd+B / Cmd+I (Ctrl+B / Ctrl+I away from macOS) must reach the same
// inline format the Bold and Italic buttons apply, and must not fire where the
// buttons would not: an IME composition owns the keys, and the read-only lock
// takes the write path away.
describe("composer format shortcuts (#1949)", () => {
  function renderEditableComposer(canEdit = true, draft = "world") {
    const onDocumentChange = vi.fn();
    const props = {
      surface: "main" as const,
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document: documentFromText(draft),
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(onDocumentChange)
    };
    const rendered = render(<Composer {...props} canEdit={canEdit} />);
    const editor = rendered.container.querySelector(".composer-inline-editor") as HTMLDivElement;
    const typed = () => {
      changeEditorText(editor, draft);
      setInlineMentionEditorSelection(editor, 0, draft.length);
    };
    onDocumentChange.mockClear();
    return { ...rendered, editor, onDocumentChange, typed };
  }

  function pressFormatKey(editor: HTMLElement, key: string, init: KeyboardEventInit = {}) {
    // jsdom reports no platform, so the composer treats Ctrl as the modifier here
    // (macOS uses Cmd; the Playwright spec covers that with the real platform).
    const event = new KeyboardEvent("keydown", {
      key,
      bubbles: true,
      cancelable: true,
      ctrlKey: true,
      ...init
    });
    act(() => {
      editor.dispatchEvent(event);
    });
    return event;
  }

  it("wraps the selection from the keyboard exactly as the toolbar button does", () => {
    for (const [key, name, expected] of [
      ["b", "Bold", "**world**"],
      ["i", "Italic", "_world_"]
    ] as const) {
      const byKeyboard = renderEditableComposer();
      byKeyboard.typed();
      const event = pressFormatKey(byKeyboard.editor, key);

      expect(event.defaultPrevented).toBe(true);
      expect(byKeyboard.editor.textContent).toBe(expected);
      expect(byKeyboard.onDocumentChange).toHaveBeenLastCalledWith(expected);
      cleanup();

      const byToolbar = renderEditableComposer();
      byToolbar.typed();
      fireEvent.click(screen.getByRole("button", { name }));
      expect(byToolbar.editor.textContent).toBe(expected);
      cleanup();
    }
  });

  it("inserts the placeholder pair at the caret when nothing is selected", () => {
    const { editor, onDocumentChange, typed } = renderEditableComposer();
    typed();
    setInlineMentionEditorSelection(editor, 5, 5);

    pressFormatKey(editor, "b");

    expect(editor.textContent).toBe("world**bold**");
    expect(onDocumentChange).toHaveBeenLastCalledWith("world**bold**");
  });

  it("leaves the keys to an IME composition", () => {
    const { editor, onDocumentChange, typed } = renderEditableComposer();
    typed();
    onDocumentChange.mockClear();

    const event = pressFormatKey(editor, "b", { isComposing: true });

    expect(event.defaultPrevented).toBe(false);
    expect(onDocumentChange).not.toHaveBeenCalled();
  });

  it("does nothing while the composer is locked", () => {
    const { editor, onDocumentChange, typed } = renderEditableComposer(false);
    typed();
    onDocumentChange.mockClear();

    pressFormatKey(editor, "b");

    expect(onDocumentChange).not.toHaveBeenCalled();
  });

  // #2005: Quote is the block mark Element binds to Cmd/Ctrl+Shift+>.
  it("prefixes every selected line with a quote marker from the keyboard", () => {
    const { editor, typed, onDocumentChange } = renderEditableComposer(true, "one\ntwo");
    typed();
    setInlineMentionEditorSelection(editor, 0, "one\ntwo".length);

    const event = pressFormatKey(editor, ">", { shiftKey: true });

    expect(event.defaultPrevented).toBe(true);
    expect(editor.textContent).toBe("> one\n> two");
    expect(onDocumentChange).toHaveBeenLastCalledWith("> one\n> two");
  });

  it("inserts the quote marker at a bare caret", () => {
    const { editor } = renderEditableComposer(true, "");
    setInlineMentionEditorSelection(editor, 0, 0);

    pressFormatKey(editor, ">", { shiftKey: true });

    expect(editor.textContent).toBe("> ");
  });

  it("leaves the quote chord to an IME composition and to the lock", () => {
    const composing = renderEditableComposer();
    composing.typed();
    composing.onDocumentChange.mockClear();
    expect(
      pressFormatKey(composing.editor, ">", { shiftKey: true, isComposing: true }).defaultPrevented
    ).toBe(false);
    expect(composing.onDocumentChange).not.toHaveBeenCalled();
    cleanup();

    const locked = renderEditableComposer(false);
    locked.typed();
    locked.onDocumentChange.mockClear();
    pressFormatKey(locked.editor, ">", { shiftKey: true });
    expect(locked.onDocumentChange).not.toHaveBeenCalled();
  });

  // #2005: the toolbar's Quote must apply the same block quote as the chord, and
  // must not stack a marker onto a line the formatter already reads as a quote.
  it("quotes the selection from the toolbar, skipping lines that already have one", () => {
    const creation = renderEditableComposer(true, "> one\ntwo");
    creation.typed();
    setInlineMentionEditorSelection(creation.editor, 0, "> one\ntwo".length);
    creation.onDocumentChange.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "Quote" }));

    expect(creation.editor.textContent).toBe("> one\n> two");
    expect(creation.onDocumentChange).toHaveBeenLastCalledWith("> one\n> two");
  });

  // #2005: one `applyBlockPrefix` serves both marks, so List keeps its own
  // "already marked" rule rather than the quote one.
  it("keeps the list button's own already-marked rule", () => {
    for (const [draft, expected] of [
      ["- one\ntwo", "- one\n- two"],
      ["* one\ntwo", "* one\n- two"],
      // the marker goes in front of the existing indentation, as before
      ["  indented", "-   indented"],
    ]) {
      const creation = renderEditableComposer(true, draft);
      creation.typed();
      setInlineMentionEditorSelection(creation.editor, 0, draft.length);

      fireEvent.click(screen.getByRole("button", { name: "List" }));

      expect(creation.editor.textContent).toBe(expected);
      creation.unmount();
    }
  });

  // #2543: Code uses single backticks only for single-line selections (and bare
  // carets) and fenced code blocks on their own lines for multiline selections,
  // including selections embedded in surrounding prose and on the edit surface.
  it("wraps single-line code selections inline and multiline selections in fenced blocks (#2543)", () => {
    const cases: Array<{
      draft: string;
      start: number;
      end: number;
      expected: string;
    }> = [
      { draft: "", start: 0, end: 0, expected: "`code`" },
      { draft: "one", start: 0, end: 3, expected: "`one`" },
      { draft: "see one here", start: 4, end: 7, expected: "see `one` here" },
      { draft: "one\ntwo", start: 0, end: 7, expected: "```\none\ntwo\n```" },
      {
        draft: "  one\n\n    two",
        start: 0,
        end: "  one\n\n    two".length,
        expected: "```\n  one\n\n    two\n```"
      },
      {
        draft: "before\none\ntwo\nafter",
        start: "before\n".length,
        end: "before\none\ntwo".length,
        expected: "before\n```\none\ntwo\n```\nafter"
      },
      {
        draft: "see one\ntwo here",
        start: "see ".length,
        end: "see one\ntwo".length,
        expected: "see \n```\none\ntwo\n```\n here"
      },
      {
        draft: "see one\ntwo\nafter",
        start: "see ".length,
        end: "see one\ntwo".length,
        expected: "see \n```\none\ntwo\n```\nafter"
      },
      {
        draft: "before\none\ntwo here",
        start: "before\n".length,
        end: "before\none\ntwo".length,
        expected: "before\n```\none\ntwo\n```\n here"
      },
      {
        draft: "one\ntwo\nafter",
        start: 0,
        end: "one\ntwo\n".length,
        expected: "```\none\ntwo\n\n```\nafter"
      },
      {
        draft: "\none\ntwo",
        start: 0,
        end: "\none\ntwo".length,
        expected: "```\n\none\ntwo\n```"
      },
      {
        draft: "```\ninner\n```",
        start: 0,
        end: "```\ninner\n```".length,
        expected: "````\n```\ninner\n```\n````"
      }
    ];

    for (const { draft, start, end, expected } of cases) {
      const creation = renderEditableComposer(true, draft);
      creation.typed();
      setInlineMentionEditorSelection(creation.editor, start, end);
      creation.onDocumentChange.mockClear();

      fireEvent.click(screen.getByRole("button", { name: "Code" }));

      expect(creation.editor.textContent).toBe(expected);
      expect(creation.onDocumentChange).toHaveBeenLastCalledWith(expected);
      creation.unmount();
    }
  });

  it("produces fenced block syntax for multiline selections on the edit surface (#2543)", () => {
    const onDocumentChange = vi.fn();
    const draft = "see one\ntwo here";
    const rendered = render(
      <Composer
        editorOnly
        surface="edit"
        composerMode={{ kind: "plain" }}
        isSending={false}
        canEdit
        roomName="Direct room"
        document={documentFromText(draft)}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(onDocumentChange)}
      />
    );
    const editor = rendered.container.querySelector(".composer-inline-editor") as HTMLDivElement;
    changeEditorText(editor, draft);
    setInlineMentionEditorSelection(editor, "see ".length, "see one\ntwo".length);
    onDocumentChange.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "Code" }));

    expect(editor.textContent).toBe("see \n```\none\ntwo\n```\n here");
    expect(onDocumentChange).toHaveBeenLastCalledWith("see \n```\none\ntwo\n```\n here");
  });
});

// #1941: while sending is locked (Secure Backup is not ready) the body refuses
// the keyboard, so no other control may write into it either.
describe("read-only composer lock (#1941)", () => {
  const writingControls = ["Bold", "Italic", "Link", "List", "Quote", "Code", "Mention", "Emoji"];
  // The controls whose handler writes through the editor's commit path; the
  // emoji button is excluded because an attribute-less click there opens the
  // picker instead of inserting.
  const templateControls = ["Bold", "Italic", "Link", "List", "Quote", "Code", "Mention"];

  function renderComposer(canEdit: boolean, document = documentFromText("")) {
    const onDocumentChange = vi.fn();
    const props = {
      surface: "main" as const,
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document,
      mentionCandidates: [
        {
          key: "@alice:example.invalid",
          label: "Alice",
          target: { kind: "user" as const, user_id: "@alice:example.invalid", display_label: "Alice" }
        }
      ],
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(onDocumentChange)
    };
    const rendered = render(<Composer {...props} canEdit={canEdit} />);
    const editor = rendered.container.querySelector(".composer-inline-editor") as HTMLDivElement;
    onDocumentChange.mockClear();
    return {
      ...rendered,
      editor,
      onDocumentChange,
      setCanEdit: (next: boolean) => rendered.rerender(<Composer {...props} canEdit={next} />)
    };
  }

  it("disables every control that would write into the locked body", () => {
    const { editor } = renderComposer(false);
    expect(editor.getAttribute("contenteditable")).toBe("false");
    for (const name of writingControls) {
      expect((screen.getByRole("button", { name }) as HTMLButtonElement).disabled).toBe(true);
    }
  });

  it("changes no text and saves no draft when the locked controls are pressed", () => {
    const { editor, onDocumentChange } = renderComposer(false);

    for (const name of writingControls) {
      fireEvent.click(screen.getByRole("button", { name }));
    }

    expect(editor.textContent).toBe("");
    expect(onDocumentChange).not.toHaveBeenCalled();
    expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole("dialog", { name: "Emoji" })).toBeNull();
  });

  it("refuses the write itself when a control is reachable while locked", () => {
    const { editor, onDocumentChange } = renderComposer(false);

    for (const name of templateControls) {
      const button = screen.getByRole("button", { name });
      // The editor refuses every write at one commit point, so a control that
      // lost its disabled attribute still cannot inject a template.
      button.removeAttribute("disabled");
      fireEvent.click(button);
    }

    expect(editor.textContent).toBe("");
    expect(onDocumentChange).not.toHaveBeenCalled();
  });

  it("keeps the send button unpainted for a draft saved before the lock", () => {
    renderComposer(false, documentFromText("Saved before the lock"));

    const send = screen.getByRole("button", { name: "Send" });
    expect((send as HTMLButtonElement).disabled).toBe(true);
    expect(send.className).not.toContain("ready");
  });

  it("offers no mention rows for a locked draft that asks for them", () => {
    const { container } = renderComposer(false, documentFromText("hey @al"));

    expect(container.querySelector(".composer-autocomplete")).toBeNull();
  });

  it("closes an open emoji picker when the lock engages", async () => {
    const { setCanEdit } = renderComposer(true);
    const emojiButton = screen.getByRole("button", { name: "Emoji" });
    fireEvent.click(emojiButton);
    await screen.findByRole("dialog", { name: "Emoji" });

    setCanEdit(false);

    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Emoji" })).toBeNull());
    expect((screen.getByRole("button", { name: "Emoji" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("writes again through the same controls once the lock lifts", () => {
    const { onDocumentChange, setCanEdit } = renderComposer(false);

    setCanEdit(true);
    const bold = screen.getByRole("button", { name: "Bold" });
    expect((bold as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(bold);

    expect(onDocumentChange).toHaveBeenLastCalledWith("**bold**");
    expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("moves focus into the More actions menu on open and restores trigger focus on menu and PollCreatorDialog close", async () => {
    const onStartPoll = vi.fn(async () => undefined);
    render(
      <Composer
        composerMode={{ kind: "plain" }}
        isSending={false}
        roomName="Direct room"
        document={documentFromText("")}
        onCancelReply={() => undefined}
        onSend={textSend(() => undefined)}
        onDocumentChange={textChange(() => undefined)}
        onStartPoll={onStartPoll}
      />
    );

    const trigger = screen.getByTestId("composer-plus-button");
    trigger.focus();
    fireEvent.click(trigger);

    const menu = screen.getByRole("menu", { name: "More actions" });
    const createPollItem = screen.getByTestId("composer-create-poll-item");
    expect(menu.contains(createPollItem)).toBe(true);
    expect(document.activeElement).toBe(createPollItem);

    fireEvent.keyDown(createPollItem, { key: "Escape" });

    expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();
    expect(document.activeElement).toBe(trigger);

    const openPollDialog = () => {
      fireEvent.click(trigger);
      fireEvent.click(screen.getByTestId("composer-create-poll-item"));
      const dialog = screen.getByTestId("poll-creator-dialog");
      expect(dialog).toBeTruthy();
      return dialog;
    };

    // 1. Escape closes the dialog and returns focus to the "+" trigger.
    openPollDialog();
    const questionInput = screen.getByTestId("poll-question-input");
    questionInput.focus();
    fireEvent.keyDown(questionInput, { key: "Escape" });
    expect(screen.queryByTestId("poll-creator-dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // 2. Backdrop mousedown closes the dialog and returns focus to the "+" trigger.
    const dialogForBackdrop = openPollDialog();
    fireEvent.mouseDown(dialogForBackdrop.parentElement as HTMLElement);
    expect(screen.queryByTestId("poll-creator-dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // 3. Cancel button closes the dialog and returns focus to the "+" trigger.
    openPollDialog();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("poll-creator-dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // 4. Submit closes the dialog and returns focus to the "+" trigger.
    openPollDialog();
    fireEvent.change(screen.getByTestId("poll-question-input"), {
      target: { value: "Lunch?" }
    });
    fireEvent.change(screen.getByTestId("poll-option-input-0"), {
      target: { value: "Ramen" }
    });
    fireEvent.change(screen.getByTestId("poll-option-input-1"), {
      target: { value: "Sushi" }
    });
    fireEvent.click(screen.getByTestId("poll-create-submit"));
    await waitFor(() => {
      expect(screen.queryByTestId("poll-creator-dialog")).toBeNull();
    });
    expect(onStartPoll).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(trigger);
  });

  it("closes an open plus menu and PollCreatorDialog when canEdit transitions to false", async () => {
    const onStartPoll = vi.fn(async () => undefined);
    const props = {
      composerMode: { kind: "plain" as const },
      isSending: false,
      roomName: "Direct room",
      document: documentFromText(""),
      onCancelReply: () => undefined,
      onSend: textSend(() => undefined),
      onDocumentChange: textChange(() => undefined),
      onStartPoll
    };
    const rendered = render(<Composer {...props} canEdit={true} />);

    // Open the "+" menu, then transition to read-only: menu closes.
    fireEvent.click(screen.getByTestId("composer-plus-button"));
    expect(screen.getByRole("menu", { name: "More actions" })).toBeTruthy();

    rendered.rerender(<Composer {...props} canEdit={false} />);
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();
    });
    expect((screen.getByTestId("composer-plus-button") as HTMLButtonElement).disabled).toBe(true);

    // Re-enable editing, open PollCreatorDialog, then transition to read-only: dialog closes.
    rendered.rerender(<Composer {...props} canEdit={true} />);
    fireEvent.click(screen.getByTestId("composer-plus-button"));
    fireEvent.click(screen.getByTestId("composer-create-poll-item"));
    expect(screen.getByTestId("poll-creator-dialog")).toBeTruthy();

    rendered.rerender(<Composer {...props} canEdit={false} />);
    await waitFor(() => {
      expect(screen.queryByTestId("poll-creator-dialog")).toBeNull();
    });
    expect((screen.getByTestId("composer-plus-button") as HTMLButtonElement).disabled).toBe(true);
  });
});
