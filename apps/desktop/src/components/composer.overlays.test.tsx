// @vitest-environment jsdom

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { useAppStore } from "../domain/appStore";
import { documentFromText } from "../domain/composerDocument";
import type { DesktopSnapshot } from "../domain/types";
import { defaultSnapshotResponse } from "../test/tauriIpcMock";
import { Composer } from "./composer";
import { ImagePacksRuntimeContext } from "./CustomEmojiImage";

const stylesCss = readFileSync(resolve(__dirname, "../styles.css"), "utf8");

function extractRule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = stylesCss.match(new RegExp(`(?:^|\\n)(${escaped}\\s*\\{[^}]*\\})`));
  return match ? match[1] : "";
}

function measuredRect(top: number, right: number, bottom: number, left: number): DOMRect {
  return {
    top,
    right,
    bottom,
    left,
    width: right - left,
    height: bottom - top,
    x: left,
    y: top,
    toJSON: () => ({})
  } as DOMRect;
}

function setViewport(width: number, height: number) {
  Object.defineProperty(window, "innerWidth", { value: width, configurable: true, writable: true });
  Object.defineProperty(window, "innerHeight", { value: height, configurable: true, writable: true });
}

function seedSnapshotWithStickers() {
  const snapshot = defaultSnapshotResponse() as unknown as DesktopSnapshot;
  const roomId = snapshot.state.ui.navigation.active_room_id ?? "!room:example.invalid";
  snapshot.state.ui.navigation.active_room_id = roomId;
  const stickerItems = [
    {
      shortcode: "bluedog",
      body: "Blue dog",
      url: "mxc://example.invalid/bluedog",
      info: { mimetype: "image/png", w: 128, h: 128 },
      effective_usage: ["emoticon", "sticker"] as const
    },
    {
      shortcode: "wave",
      body: "Friendly wave",
      url: "mxc://example.invalid/wave",
      info: { mimetype: "image/png", w: 128, h: 128 },
      effective_usage: ["emoticon", "sticker"] as const
    }
  ];
  snapshot.state.domain.image_packs = {
    load: { kind: "loaded" },
    account_pack: {
      scope: { kind: "account" },
      pack: {
        display_name: "Test Pack",
        usage: ["emoticon", "sticker"]
      },
      images: {
        bluedog: {
          url: "mxc://example.invalid/bluedog",
          body: "Blue dog",
          info: { mimetype: "image/png", w: 128, h: 128 },
          usage: ["emoticon", "sticker"]
        },
        wave: {
          url: "mxc://example.invalid/wave",
          body: "Friendly wave",
          info: { mimetype: "image/png", w: 128, h: 128 },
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
            display_name: "Test Pack",
            items: stickerItems.map((item) => ({ ...item, effective_usage: [...item.effective_usage] }))
          }
        ],
        sticker_sections: [
          {
            id: "account",
            scope: { kind: "account" },
            display_name: "Test Pack",
            items: stickerItems.map((item) => ({ ...item, effective_usage: [...item.effective_usage] }))
          }
        ],
        mxc_lookup: {}
      },
      by_room: {}
    }
  };
  useAppStore.setState({ snapshot: snapshot as never, stateGeneration: 1 });
}

function assertZeroScroll(shell: HTMLElement) {
  expect(window.scrollY).toBe(0);
  expect(document.documentElement.scrollTop).toBe(0);
  expect(shell.scrollTop).toBe(0);
}

describe("Composer overlays: StickerPicker (#2464) and PollCreatorDialog (#2468)", () => {
  const originalInnerWidth = window.innerWidth;
  const originalInnerHeight = window.innerHeight;
  let styleTag: HTMLStyleElement | null = null;

  beforeEach(() => {
    setViewport(1280, 800);
    Object.defineProperty(window, "scrollY", { value: 0, configurable: true, writable: true });
    document.documentElement.scrollTop = 0;

    styleTag = document.createElement("style");
    styleTag.textContent = [
      extractRule(".emoji-picker"),
      extractRule(".sticker-picker"),
      extractRule(".sticker-picker-body"),
      extractRule(".dialog-overlay"),
      extractRule(".dialog-box"),
      extractRule(".dialog-box.poll-creator-dialog"),
      extractRule(".poll-creator-body")
    ].join("\n");
    document.head.append(styleTag);
  });

  afterEach(() => {
    cleanup();
    styleTag?.remove();
    styleTag = null;
    useAppStore.setState({ snapshot: null, stateGeneration: 0 });
    setViewport(originalInnerWidth, originalInnerHeight);
  });

  test("sticker picker portals to body with fixed positioning above a bottom-edge button, keeps scroll at 0, and Esc removes it cleanly (#2464)", () => {
    seedSnapshotWithStickers();
    const sendSticker = vi.fn(async () => undefined);

    render(
      <div className="desktop" data-testid="app-shell">
        <header className="titlebar" data-testid="app-titlebar" />
        <ImagePacksRuntimeContext.Provider
          value={{ requestThumbnail: vi.fn(), sendSticker }}
        >
          <Composer
            canEdit
            composerMode={{ kind: "plain" }}
            isSending={false}
            roomName="Synthetic room"
            document={documentFromText("")}
            onCancelReply={vi.fn()}
            onSend={vi.fn()}
            onDocumentChange={vi.fn()}
          />
        </ImagePacksRuntimeContext.Provider>
      </div>
    );

    const shell = screen.getByTestId("app-shell");
    const composerSection = shell.querySelector("section.composer") as HTMLElement;
    const stickerButton = screen.getByRole("button", { name: "Send sticker" });
    // Anchor near bottom edge of 1280x800 viewport.
    stickerButton.getBoundingClientRect = () => measuredRect(744, 508, 772, 480);

    expect(stickerButton.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(stickerButton);

    expect(stickerButton.getAttribute("aria-expanded")).toBe("true");
    const dialog = screen.getByRole("dialog", { name: "Sticker picker" });

    // Portaled to body-level overlay layer, never inside the composer or shell.
    expect(dialog.parentElement).toBe(document.body);
    expect(composerSection.contains(dialog)).toBe(false);
    expect(shell.contains(dialog)).toBe(false);

    // Viewport-fixed overlay above the Send sticker button (744 - 6 - 360 = 378).
    const computed = window.getComputedStyle(dialog);
    expect(computed.position).toBe("fixed");
    expect(computed.zIndex).toBe("80");
    expect(dialog.style.inlineSize).toBe("340px");
    expect(dialog.style.blockSize).toBe("360px");
    expect(dialog.style.left).toBe("480px");
    expect(dialog.style.top).toBe("378px");

    // Focus moves to the search input without scrolling document or shell.
    const searchInput = screen.getByRole("textbox", { name: "Search stickers" });
    expect(document.activeElement).toBe(searchInput);
    assertZeroScroll(shell);

    // Tabbing into the sticker items keeps document and shell scroll at 0.
    const firstSticker = screen.getByRole("button", { name: "Send sticker Blue dog" });
    fireEvent.keyDown(searchInput, { key: "Tab" });
    firstSticker.focus();
    expect(document.activeElement).toBe(firstSticker);
    assertZeroScroll(shell);

    // Esc removes the popover completely and resets button expanded state and focus.
    fireEvent.keyDown(firstSticker, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.querySelector(".sticker-picker")).toBeNull();
    expect(stickerButton.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(stickerButton);
    assertZeroScroll(shell);
  });

  test("sticker picker clamps within a short/narrow viewport near bottom-right corner and ignores composing Escape (#2464)", () => {
    setViewport(600, 320);
    seedSnapshotWithStickers();

    render(
      <div className="desktop" data-testid="app-shell">
        <ImagePacksRuntimeContext.Provider
          value={{ requestThumbnail: vi.fn(), sendSticker: vi.fn(async () => undefined) }}
        >
          <Composer
            canEdit
            composerMode={{ kind: "plain" }}
            isSending={false}
            roomName="Synthetic room"
            document={documentFromText("")}
            onCancelReply={vi.fn()}
            onSend={vi.fn()}
            onDocumentChange={vi.fn()}
          />
        </ImagePacksRuntimeContext.Provider>
      </div>
    );

    const stickerButton = screen.getByRole("button", { name: "Send sticker" });
    stickerButton.getBoundingClientRect = () => measuredRect(276, 580, 304, 552);

    fireEvent.click(stickerButton);
    const dialog = screen.getByRole("dialog", { name: "Sticker picker" });

    // Clamped inside 600x320 with 16px margin: blockSize = 320 - 32 = 288, top = 16,
    // aligned to end: 580 - 340 = 240.
    expect(dialog.style.inlineSize).toBe("340px");
    expect(dialog.style.blockSize).toBe("288px");
    expect(dialog.style.left).toBe("240px");
    expect(dialog.style.top).toBe("16px");

    // IME composing Escape must not close the picker.
    const searchInput = screen.getByRole("textbox", { name: "Search stickers" });
    fireEvent.keyDown(searchInput, { key: "Escape", isComposing: true });
    expect(screen.getByRole("dialog", { name: "Sticker picker" })).toBe(dialog);

    fireEvent.keyDown(searchInput, { key: "Escape", keyCode: 229 });
    expect(screen.getByRole("dialog", { name: "Sticker picker" })).toBe(dialog);

    fireEvent.keyDown(searchInput, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(stickerButton.getAttribute("aria-expanded")).toBe("false");
  });

  test("Create poll opens as a body-portaled native modal dialog with own scroll, keeps scroll at 0 across open, tab, and repeated Add option, and Esc removes it (#2468)", () => {
    const onStartPoll = vi.fn(async () => undefined);

    render(
      <div className="desktop" data-testid="app-shell">
        <header className="titlebar" data-testid="app-titlebar" />
        <Composer
          canEdit
          composerMode={{ kind: "plain" }}
          isSending={false}
          roomName="Synthetic room"
          document={documentFromText("")}
          onCancelReply={vi.fn()}
          onSend={vi.fn()}
          onDocumentChange={vi.fn()}
          onStartPoll={onStartPoll}
        />
      </div>
    );

    const shell = screen.getByTestId("app-shell");
    const composerSection = shell.querySelector("section.composer") as HTMLElement;
    const plusButton = screen.getByTestId("composer-plus-button");

    fireEvent.click(plusButton);
    fireEvent.click(screen.getByTestId("composer-create-poll-item"));

    const dialog = screen.getByRole("dialog", { name: "Create poll" });
    expect(dialog.tagName).toBe("DIALOG");
    expect(dialog.hasAttribute("open")).toBe(true);
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(dialog.classList.contains("dialog-overlay")).toBe(true);

    // Portaled to body-level overlay layer, never laid out inside the composer or shell.
    expect(dialog.parentElement).toBe(document.body);
    expect(composerSection.contains(dialog)).toBe(false);
    expect(shell.contains(dialog)).toBe(false);

    const overlayStyle = window.getComputedStyle(dialog);
    expect(overlayStyle.position).toBe("fixed");
    expect(overlayStyle.zIndex).toBe("80");

    // Inner dialog box uses shared dialog styling and has its own scroll container.
    const card = screen.getByTestId("poll-creator-dialog");
    expect(dialog.contains(card)).toBe(true);
    expect(card.classList.contains("dialog-box")).toBe(true);
    expect(card.classList.contains("poll-creator-dialog")).toBe(true);
    expect(card.classList.contains("modal-card")).toBe(false);

    const scrollBody = card.querySelector(".poll-creator-body") as HTMLElement | null;
    expect(scrollBody).not.toBeNull();
    expect(window.getComputedStyle(scrollBody!).overflowY).toBe("auto");

    const cancelButton = screen.getByRole("button", { name: "Cancel" });
    const createButton = screen.getByTestId("poll-create-submit");
    expect(cancelButton.classList.contains("dialog-button")).toBe(true);
    expect(createButton.classList.contains("dialog-button")).toBe(true);
    expect(createButton.classList.contains("is-primary")).toBe(true);
    expect(scrollBody!.contains(cancelButton)).toBe(false);
    expect(scrollBody!.contains(createButton)).toBe(false);

    // Initial focus lands on Question without scrolling document or shell.
    const questionInput = screen.getByTestId("poll-question-input");
    expect(document.activeElement).toBe(questionInput);
    assertZeroScroll(shell);

    // Tab into options and press Add option 6 times (8 option rows total).
    fireEvent.keyDown(questionInput, { key: "Tab" });
    const addOptionButton = screen.getByTestId("poll-add-option");
    addOptionButton.focus();
    for (let i = 0; i < 6; i += 1) {
      fireEvent.click(addOptionButton);
    }

    const lastOption = screen.getByTestId("poll-option-input-7");
    expect(scrollBody!.contains(lastOption)).toBe(true);
    expect(composerSection.contains(lastOption)).toBe(false);
    lastOption.focus();
    expect(document.activeElement).toBe(lastOption);
    assertZeroScroll(shell);

    // Esc removes the dialog completely, restores focus to "+", and keeps scroll at 0.
    fireEvent.keyDown(lastOption, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByTestId("poll-creator-dialog")).toBeNull();
    expect(document.querySelector(".dialog-overlay")).toBeNull();
    expect(plusButton.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(plusButton);
    assertZeroScroll(shell);
  });

  test("Emoji picker behaviour remains unchanged: body-portaled, fixed, placed above the Emoji button", async () => {
    render(
      <div className="desktop" data-testid="app-shell">
        <Composer
          canEdit
          composerMode={{ kind: "plain" }}
          isSending={false}
          roomName="Synthetic room"
          document={documentFromText("")}
          onCancelReply={vi.fn()}
          onSend={vi.fn()}
          onDocumentChange={vi.fn()}
        />
      </div>
    );

    const shell = screen.getByTestId("app-shell");
    const emojiButton = screen.getByRole("button", { name: "Emoji" });
    emojiButton.getBoundingClientRect = () => measuredRect(744, 448, 772, 420);

    fireEvent.click(emojiButton);
    const dialog = await waitFor(() => screen.getByRole("dialog", { name: "Emoji" }));

    expect(dialog.parentElement).toBe(document.body);
    expect(window.getComputedStyle(dialog).position).toBe("fixed");
    expect(window.getComputedStyle(dialog).zIndex).toBe("80");
    expect(dialog.style.inlineSize).toBe("380px");
    expect(dialog.style.blockSize).toBe("520px");
    expect(dialog.style.left).toBe("420px");
    expect(dialog.style.top).toBe("218px");
    assertZeroScroll(shell);

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(emojiButton.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(emojiButton);
    assertZeroScroll(shell);
  });
});
