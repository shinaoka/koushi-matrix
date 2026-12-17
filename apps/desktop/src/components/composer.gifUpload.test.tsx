// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { useAppStore } from "../domain/appStore";
import type { DesktopSnapshot } from "../domain/types";
import { defaultSnapshotResponse } from "../test/tauriIpcMock";
import { Composer } from "./composer";
import { GifPickerRuntimeContext } from "./GifPickerRuntimeContext";

// Minimal 2-frame animated GIF89a with NETSCAPE2.0 loop extension.
const TWO_FRAME_ANIMATED_GIF = new Uint8Array([
  0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 2, 0, 2, 0, 0x80, 0x00, 0x00,
  0xff, 0x00, 0x00, 0x00, 0x00, 0xff,
  0x21, 0xff, 0x0b, 0x4e, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30,
  0x03, 0x01, 0x00, 0x00, 0x00,
  0x21, 0xf9, 0x04, 0x04, 0x0a, 0x00, 0x00, 0x00,
  0x2c, 0x00, 0x00, 0x00, 0x00, 2, 0, 2, 0, 0x00,
  0x02, 0x02, 0x44, 0x01, 0x00,
  0x21, 0xf9, 0x04, 0x04, 0x0a, 0x00, 0x00, 0x00,
  0x2c, 0x00, 0x00, 0x00, 0x00, 2, 0, 2, 0, 0x00,
  0x02, 0x02, 0x4c, 0x01, 0x00,
  0x3b
]);

function makeGifFile(name = "party.gif"): File {
  return new File([TWO_FRAME_ANIMATED_GIF], name, { type: "image/gif" });
}

describe("Composer GIF upload preservation and opt-in picker (#2202)", () => {
  afterEach(() => {
    cleanup();
    useAppStore.setState({ snapshot: null, stateGeneration: 0 });
  });

  test("attach, paste, and drag-drop of a .gif preserve verbatim animated GIF bytes", async () => {
    const onAttachFiles = vi.fn();
    const snapshot = defaultSnapshotResponse();
    useAppStore.setState({ snapshot: snapshot as never, stateGeneration: 1 });

    render(
      <Composer
        ariaLabel="Message room"
        canEdit
        composerMode={{ kind: "plain" }}
        document={{ version: 2, inlines: [] }}
        draftKey="room:!gif:example.invalid"
        isSending={false}
        roomName="GIF Test"
        onAttachFiles={onAttachFiles}
        onCancelReply={vi.fn()}
        onDocumentChange={vi.fn()}
        onSend={vi.fn()}
      />
    );

    // 1. Attach via file input.
    const fileInput = document.querySelector<HTMLInputElement>(".composer-file-input");
    expect(fileInput).not.toBeNull();
    const attachFile = makeGifFile("attach.gif");
    fireEvent.change(fileInput!, { target: { files: [attachFile] } });

    // 2. Paste via clipboard.
    const editor = screen.getByRole("textbox", { name: "Message room" });
    const pasteFile = makeGifFile("paste.gif");
    fireEvent.paste(editor, {
      clipboardData: {
        files: [pasteFile],
        items: [{ kind: "file", type: "image/gif", getAsFile: () => pasteFile }],
        types: ["Files"]
      }
    });

    // 3. Drag-and-drop onto composer.
    const section = screen.getByRole("region", { name: "Message room" });
    const dropFile = makeGifFile("drop.gif");
    fireEvent.drop(section, {
      dataTransfer: {
        files: [dropFile],
        items: [{ kind: "file", type: "image/gif", getAsFile: () => dropFile }],
        types: ["Files"]
      }
    });

    await waitFor(() => {
      expect(onAttachFiles).toHaveBeenCalledTimes(3);
    });

    for (const [index, expectedName] of ["attach.gif", "paste.gif", "drop.gif"].entries()) {
      const stagedFiles = onAttachFiles.mock.calls[index]?.[0] as File[];
      expect(stagedFiles).toHaveLength(1);
      expect(stagedFiles[0].name).toBe(expectedName);
      expect(stagedFiles[0].type).toBe("image/gif");
      const bytes = new Uint8Array(await stagedFiles[0].arrayBuffer());
      expect(Array.from(bytes)).toEqual(Array.from(TWO_FRAME_ANIMATED_GIF));
    }
  });

  test("GIF picker button is hidden by default; enabling stages preview and sends provider URL without upload", async () => {
    const onSend = vi.fn();
    const onAttachFiles = vi.fn();
    const snapshot = defaultSnapshotResponse();
    useAppStore.setState({ snapshot: snapshot as never, stateGeneration: 1 });

    const { rerender } = render(
      <Composer
        ariaLabel="Message room"
        canEdit
        composerMode={{ kind: "plain" }}
        document={{ version: 2, inlines: [] }}
        draftKey="room:!gif2:example.invalid"
        isSending={false}
        roomName="GIF Test"
        onAttachFiles={onAttachFiles}
        onCancelReply={vi.fn()}
        onDocumentChange={vi.fn()}
        onSend={onSend}
      />
    );

    // Off by default: GIF button must NOT appear.
    expect(screen.queryByTestId("composer-gif-button")).toBeNull();

    // Enable GIF picker + populate one synthetic Giphy search result in Rust state.
    const enabledSnapshot = defaultSnapshotResponse() as unknown as DesktopSnapshot;
    enabledSnapshot.state.domain.settings.values.gif_picker.enabled = true;
    enabledSnapshot.state.domain.gif_picker = {
      api_key_configured: true,
      key_mutation: { kind: "idle" },
      search: {
        kind: "ready",
        request_id: 1,
        query_kind: "trending",
        results: [
          {
            id: "giphy-1",
            title: "Synthetic Dance",
            preview_url: "https://media.giphy.com/media/abc/200w.gif",
            media_url: "https://media.giphy.com/media/abc/giphy.gif",
            width: 320,
            height: 240,
            preview_width: 200,
            preview_height: 150
          }
        ],
        has_more: false,
        next_offset: 1
      },
      media_cache: {
        "https://media.giphy.com/media/abc/200w.gif": {
          kind: "ready",
          source_ref: "data:image/gif;base64,R0lGODlhAgACAIAHAP8AAAD/ACH5BAkKAAEALAAAAAACAAIAAgIElI+pBwA7",
          width: 200,
          height: 150,
          byte_count: 512
        },
        "https://media.giphy.com/media/abc/giphy.gif": {
          kind: "ready",
          source_ref: "data:image/gif;base64,R0lGODlhAgACAIAHAP8AAAD/ACH5BAkKAAEALAAAAAACAAIAAgIElI+pBwA7",
          width: 320,
          height: 240,
          byte_count: 1024
        }
      }
    };
    useAppStore.setState({ snapshot: enabledSnapshot as never, stateGeneration: 2 });

    const fetchRemoteGifMedia = vi.fn(async () => undefined);
    rerender(
      <GifPickerRuntimeContext.Provider
        value={{
          setGifProviderApiKey: vi.fn(async () => undefined),
          clearGifProviderApiKey: vi.fn(async () => undefined),
          queryGifPicker: vi.fn(async () => undefined),
          fetchRemoteGifMedia,
          resetGifPickerSearch: vi.fn(async () => undefined)
        }}
      >
        <Composer
          ariaLabel="Message room"
          canEdit
          composerMode={{ kind: "plain" }}
          document={{ version: 2, inlines: [] }}
          draftKey="room:!gif2:example.invalid"
          isSending={false}
          roomName="GIF Test"
          onAttachFiles={onAttachFiles}
          onCancelReply={vi.fn()}
          onDocumentChange={vi.fn()}
          onSend={onSend}
        />
      </GifPickerRuntimeContext.Provider>
    );

    fireEvent.click(screen.getByTestId("composer-gif-button"));
    expect(screen.getByTestId("gif-picker-dialog")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Select GIF Synthetic Dance" }));
    // Pending GIF preview plays in composer before sending.
    expect(screen.getByTestId("composer-pending-gif")).toBeTruthy();
    expect(onSend).not.toHaveBeenCalled();

    // Send posts provider URL as normal text without any file upload.
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(onSend).toHaveBeenCalledWith({
      version: 2,
      inlines: [{ kind: "text", text: "https://media.giphy.com/media/abc/giphy.gif" }]
    });
    expect(onAttachFiles).not.toHaveBeenCalled();
    expect(screen.queryByTestId("composer-pending-gif")).toBeNull();
  });
});
