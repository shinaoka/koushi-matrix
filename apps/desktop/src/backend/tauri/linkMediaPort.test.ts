/* @vitest-environment jsdom */

import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setRendererSelectedAccountTabId } from "../client";
import {
  MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS,
  MEDIA_LEASE_CAPACITY_ERROR,
  mediaDownloadMimeToken
} from "../linkMediaPort";
import { tauriLinkMediaPort } from "./linkMediaPort";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: vi.fn((path: string) => `asset://${path}`),
  invoke: vi.fn(async (command: string) =>
    command === "default_media_save_path"
      ? "/downloads/default.png"
      : command === "hold_downloaded_media"
        ? 42
        : undefined
  )
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: vi.fn(async () => "/downloads/chosen.png")
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(async () => undefined)
}));

const defaultInvoke = vi.mocked(invoke).getMockImplementation();

afterEach(() => {
  vi.useRealTimers();
  setRendererSelectedAccountTabId(null);
  vi.clearAllMocks();
  // A test that replaces `invoke` for one scenario must not leak it.
  vi.mocked(invoke).mockImplementation(defaultInvoke!);
});

const DOWNLOAD_REF = "download/1234567890123456/6543210987654321";

describe("Tauri link/media port", () => {
  it("opens through Tauri and falls back to an isolated browser window", async () => {
    await tauriLinkMediaPort.openHttpUrl("https://example.com/");
    expect(openUrl).toHaveBeenCalledWith("https://example.com/");

    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    vi.mocked(openUrl).mockRejectedValueOnce(new Error("unavailable"));
    await tauriLinkMediaPort.openHttpUrl("https://fallback.example/");
    expect(windowOpen).toHaveBeenCalledWith(
      "https://fallback.example/",
      "_blank",
      "noopener,noreferrer"
    );
  });

  it("passes web URLs through and converts local media paths", () => {
    expect(tauriLinkMediaPort.mediaSourceUrl("https://example.invalid/image.png")).toBe(
      "https://example.invalid/image.png"
    );
    expect(tauriLinkMediaPort.mediaSourceUrl("asset://localhost/avatar.png")).toBe(
      "asset://localhost/avatar.png"
    );
    expect(tauriLinkMediaPort.mediaSourceUrl("file:///tmp/avatar%20image.png")).toBe(
      "asset:///tmp/avatar image.png"
    );
    expect(convertFileSrc).toHaveBeenCalledWith("/tmp/avatar image.png");
    expect(tauriLinkMediaPort.mediaSourceUrl("/tmp/media-downloads/report.pdf")).toBe(
      "asset:///tmp/media-downloads/report.pdf"
    );
  });

  it("mints the desktop thumbnail URI only for a validated opaque Core reference", () => {
    expect(tauriLinkMediaPort.renderableThumbnailSourceUrl("avatar/0123456789abcdef")).toBe(
      "koushi-thumbnail://localhost/avatar/0123456789abcdef"
    );
    expect(
      tauriLinkMediaPort.renderableThumbnailSourceUrl("link-preview/fedcba9876543210")
    ).toBe("koushi-thumbnail://localhost/link-preview/fedcba9876543210");
    expect(tauriLinkMediaPort.renderableThumbnailSourceUrl("data:image/gif;base64,R0lGODlh")).toBe(
      "data:image/gif;base64,R0lGODlh"
    );
    expect(tauriLinkMediaPort.renderableThumbnailSourceUrl("../private.bin")).toBeNull();
    expect(
      tauriLinkMediaPort.renderableThumbnailSourceUrl(
        "koushi-thumbnail://localhost/avatar/already-minted"
      )
    ).toBeNull();
  });

  it("mints a media protocol URL only for a validated download ref", () => {
    expect(
      tauriLinkMediaPort.renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "image/png")
    ).toBe(
      "koushi-media://localhost/download/png/1234567890123456/6543210987654321"
    );
    expect(
      tauriLinkMediaPort.renderableMediaDownloadSourceUrl(
        DOWNLOAD_REF,
        "image/jpeg; charset=binary"
      )
    ).toBe(
      "koushi-media://localhost/download/jpg/1234567890123456/6543210987654321"
    );
    expect(
      tauriLinkMediaPort.renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "image/jpg")
    ).toBe(
      "koushi-media://localhost/download/jpg/1234567890123456/6543210987654321"
    );
    expect(
      tauriLinkMediaPort.mediaSourceUrl(DOWNLOAD_REF, "image/png")
    ).toBe(
      "koushi-media://localhost/download/png/1234567890123456/6543210987654321"
    );
    expect(
      tauriLinkMediaPort.renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "application/pdf")
    ).toBeNull();
    expect(
      tauriLinkMediaPort.renderableMediaDownloadSourceUrl("../private.bin", "image/png")
    ).toBeNull();
    expect(
      tauriLinkMediaPort.renderableMediaDownloadSourceUrl(
        "download/1/2/3",
        "image/png"
      )
    ).toBeNull();
    expect(tauriLinkMediaPort.mediaSourceUrl(DOWNLOAD_REF, "application/pdf")).toBe("");
  });

  it("maps WAV MIME aliases to the wav protocol token and stays in sync with Rust MIME_TOKENS (#2387)", () => {
    for (const mimeType of [
      "audio/wav",
      "audio/x-wav",
      "audio/vnd.wave",
      "audio/wave",
      "audio/x-pn-wav",
      "AUDIO/VND.WAVE; codecs=1"
    ]) {
      expect(mediaDownloadMimeToken(mimeType), mimeType).toBe("wav");
    }

    const tsSource = readFileSync(resolve(__dirname, "../linkMediaPort.ts"), "utf8");
    const tsBlock = tsSource.match(/const MEDIA_DOWNLOAD_MIME_TOKENS[^=]*=\s*\{([\s\S]*?)\};/)?.[1];
    expect(tsBlock).toBeDefined();
    const tsTokens = new Set(
      Array.from(tsBlock!.matchAll(/:\s*"([^"]+)"/g), (match) => match[1])
    );

    const rustSource = readFileSync(
      resolve(__dirname, "../../../src-tauri/src/media_download.rs"),
      "utf8"
    );
    const rustBlock = rustSource.match(/const MIME_TOKENS[^=]*=\s*&\[([\s\S]*?)\];/)?.[1];
    expect(rustBlock).toBeDefined();
    const rustTokens = Array.from(
      rustBlock!.matchAll(/\(\s*"([^"]+)"\s*,\s*"[^"]+"\s*\)/g),
      (match) => match[1]
    );

    expect(rustTokens.length).toBeGreaterThan(0);
    expect(new Set(rustTokens).size).toBe(rustTokens.length);
    expect(Array.from(tsTokens).sort()).toEqual([...rustTokens].sort());
  });

  it("mints the Windows localhost thumbnail URI on Windows", () => {
    const platform = Object.getOwnPropertyDescriptor(window.navigator, "platform");
    Object.defineProperty(window.navigator, "platform", {
      value: "Win32",
      configurable: true
    });
    try {
      expect(tauriLinkMediaPort.renderableThumbnailSourceUrl("avatar/0123456789abcdef")).toBe(
        "http://koushi-thumbnail.localhost/avatar/0123456789abcdef"
      );
      expect(
        tauriLinkMediaPort.renderableThumbnailSourceUrl("link-preview/fedcba9876543210")
      ).toBe("http://koushi-thumbnail.localhost/link-preview/fedcba9876543210");
      expect(
        tauriLinkMediaPort.renderableMediaDownloadSourceUrl(DOWNLOAD_REF, "image/png")
      ).toBe(
        "http://koushi-media.localhost/download/png/1234567890123456/6543210987654321"
      );
    } finally {
      if (platform) {
        Object.defineProperty(window.navigator, "platform", platform);
      }
    }
  });

  it("preserves the default-path, dialog and save command contract", async () => {
    await tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, ' report:*?.png ', null);

    // #1135: Core owns the naming policy, so it receives the attachment's own
    // filename and the facts the renderer resolved.
    expect(invoke).toHaveBeenCalledWith("default_media_save_path", {
      filename: " report:*?.png ",
      mediaKind: "file",
      timestampMs: null,
      utcOffsetMinutes: 0,
      localNamePrefix: "Koushi_Image"
    });
    expect(saveDialog).toHaveBeenCalledWith({
      title: "Download report_.png",
      defaultPath: "/downloads/default.png"
    });
    expect(invoke).toHaveBeenCalledWith("save_downloaded_media", {
      sourceRef: DOWNLOAD_REF,
      destinationPath: "/downloads/chosen.png"
    });
  });

  it("passes the generic-image facts a timestamped name needs (#1135)", async () => {
    // 2026-10-05T09:19:00Z; the offset the platform resolves for that instant is
    // forwarded as minutes ahead of UTC, which is what Core's policy expects.
    const timestampMs = 1_791_191_940_000;
    await tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "image.png", {
      kind: "image",
      timestampMs
    });

    expect(invoke).toHaveBeenCalledWith("default_media_save_path", {
      filename: "image.png",
      mediaKind: "image",
      timestampMs,
      utcOffsetMinutes: -new Date(timestampMs).getTimezoneOffset(),
      localNamePrefix: "Koushi_Image"
    });
  });

  it("forwards an empty filename to the naming policy instead of renaming it first", async () => {
    await tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "   ", {
      kind: "image",
      timestampMs: null
    });

    expect(invoke).toHaveBeenCalledWith("default_media_save_path", {
      filename: "   ",
      mediaKind: "image",
      timestampMs: null,
      utcOffsetMinutes: 0,
      localNamePrefix: "Koushi_Image"
    });
  });

  it("binds account media saves to the selected tab", async () => {
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);
    await tauriLinkMediaPort.saveMediaFile(
      DOWNLOAD_REF,
      "media.png",
      null,
      accountTabId
    );

    expect(invoke).toHaveBeenCalledWith("save_downloaded_media", {
      sourceRef: DOWNLOAD_REF,
      destinationPath: "/downloads/chosen.png",
      accountTabId
    });
  });

  it("rejects an account media save if its tab changes while the dialog is open", async () => {
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);
    vi.mocked(saveDialog).mockImplementationOnce(async () => {
      setRendererSelectedAccountTabId("account:bob");
      return "/downloads/chosen.png";
    });

    await expect(
      tauriLinkMediaPort.saveMediaFile(
        DOWNLOAD_REF,
        "media.png",
        null,
        accountTabId
      )
    ).rejects.toThrow("account tab is no longer selected");
    expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());
  });

  it("does not save when the dialog is cancelled", async () => {
    vi.mocked(saveDialog).mockResolvedValueOnce(null);
    await tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "media.png", null);

    expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());
    // The hold taken before the dialog is released on cancel too (#2509).
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", { leaseId: 42 });
  });

  it("holds the cached file from before the dialog until the copy is done (#2509)", async () => {
    const order: string[] = [];
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      order.push(command);
      if (command === "default_media_save_path") return "/downloads/default.png";
      if (command === "hold_downloaded_media") return 42;
      return undefined;
    });
    vi.mocked(saveDialog).mockImplementationOnce(async () => {
      order.push("dialog");
      return "/downloads/chosen.png";
    });

    await tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "media.png", null);

    expect(invoke).toHaveBeenCalledWith("hold_downloaded_media", { sourceRef: DOWNLOAD_REF });
    expect(order).toEqual([
      "hold_downloaded_media",
      "default_media_save_path",
      "dialog",
      "save_downloaded_media",
      "release_downloaded_media"
    ]);
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", { leaseId: 42 });
  });

  it("releases the hold when the save itself fails (#2509)", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "hold_downloaded_media") return 7;
      if (command === "save_downloaded_media") throw new Error("disk full");
      return undefined;
    });

    await expect(
      tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "media.png", null)
    ).rejects.toThrow("disk full");
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", { leaseId: 7 });
  });

  it("refuses to save a managed download without an active hold (#2605)", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) =>
      command === "hold_downloaded_media" ? null : undefined
    );

    await expect(
      tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "media.png", null)
    ).rejects.toThrow("managed media hold could not be acquired");
    expect(saveDialog).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());
    expect(invoke).not.toHaveBeenCalledWith("release_downloaded_media", expect.anything());
  });

  it("rejects saving a thumbnail or preview ref as the original (#2605 AC7)", async () => {
    await expect(
      tauriLinkMediaPort.saveMediaFile(`${DOWNLOAD_REF}/480x360`, "media.png", null)
    ).rejects.toThrow("cannot save a preview as the original media file");
    await expect(
      tauriLinkMediaPort.saveMediaFile("gif-remote/0123456789abcdef", "anim.gif", null)
    ).rejects.toThrow("cannot save a preview as the original media file");
    expect(invoke).not.toHaveBeenCalled();
    expect(saveDialog).not.toHaveBeenCalled();
  });

  it("reports null instead of undefined when holdDownloadedMedia rejects with lease_capacity or an IPC error (#2605 F2)", async () => {
    vi.mocked(invoke).mockRejectedValueOnce(MEDIA_LEASE_CAPACITY_ERROR);
    await expect(
      tauriLinkMediaPort.holdDownloadedMedia(DOWNLOAD_REF, "account:alice")
    ).resolves.toBeNull();

    vi.mocked(invoke).mockRejectedValueOnce(new Error("ipc channel closed"));
    await expect(
      tauriLinkMediaPort.holdDownloadedMedia(DOWNLOAD_REF, "account:alice")
    ).resolves.toBeNull();
  });

  it("renews the save hold on the 10-minute heartbeat while the dialog stays open and stops on settle (#2605 F3)", async () => {
    vi.useFakeTimers();
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);
    let resolveDialog: (path: string | null) => void = () => undefined;
    vi.mocked(saveDialog).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveDialog = resolve;
        })
    );
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "hold_downloaded_media") return 42;
      if (command === "default_media_save_path") return "/downloads/default.png";
      if (command === "renew_downloaded_media_lease") return true;
      return undefined;
    });

    const savePromise = tauriLinkMediaPort.saveMediaFile(
      DOWNLOAD_REF,
      "media.png",
      null,
      accountTabId
    );
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);

    expect(invoke).toHaveBeenCalledWith("renew_downloaded_media_lease", {
      leaseId: 42,
      accountTabId
    });
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "hold_downloaded_media")
    ).toHaveLength(1);

    resolveDialog("/downloads/chosen.png");
    await savePromise;

    expect(invoke).toHaveBeenCalledWith("save_downloaded_media", {
      sourceRef: DOWNLOAD_REF,
      destinationPath: "/downloads/chosen.png",
      accountTabId
    });
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", {
      leaseId: 42,
      accountTabId
    });

    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "renew_downloaded_media_lease")
    ).toHaveLength(1);
  });

  it("re-holds and adopts a replacement lease when save renewal is refused or fails (#2605 F3)", async () => {
    vi.useFakeTimers();
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);
    let resolveDialog: (path: string | null) => void = () => undefined;
    vi.mocked(saveDialog).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveDialog = resolve;
        })
    );
    let holdAttempt = 0;
    let renewAttempt = 0;
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "hold_downloaded_media") {
        holdAttempt += 1;
        return holdAttempt === 1 ? 42 : holdAttempt === 2 ? 99 : 100;
      }
      if (command === "default_media_save_path") return "/downloads/default.png";
      if (command === "renew_downloaded_media_lease") {
        renewAttempt += 1;
        if (renewAttempt === 1) return false;
        if (renewAttempt === 2) throw new Error("ipc timeout");
        return true;
      }
      return undefined;
    });

    const savePromise = tauriLinkMediaPort.saveMediaFile(
      DOWNLOAD_REF,
      "media.png",
      null,
      accountTabId
    );
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);

    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "renew_downloaded_media_lease")
        .map(([, args]) => args)
    ).toEqual([
      { leaseId: 42, accountTabId },
      { leaseId: 99, accountTabId },
      { leaseId: 100, accountTabId }
    ]);

    resolveDialog("/downloads/chosen.png");
    await savePromise;

    expect(invoke).toHaveBeenCalledWith("save_downloaded_media", {
      sourceRef: DOWNLOAD_REF,
      destinationPath: "/downloads/chosen.png",
      accountTabId
    });
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", {
      leaseId: 100,
      accountTabId
    });
    // #2605 review B3: a refused or failed renewal does not prove Core dropped
    // the old lease, so each old id is released before its replacement hold.
    const leaseCalls = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "release_downloaded_media" || cmd === "hold_downloaded_media")
      .map(([cmd, args]) =>
        cmd === "hold_downloaded_media" ? "hold" : `release:${(args as { leaseId: number }).leaseId}`
      );
    expect(leaseCalls).toEqual(["hold", "release:42", "hold", "release:99", "hold", "release:100"]);
  });

  it("refuses the save copy when re-hold returns null or rejects after renewal loss (#2605 F3)", async () => {
    vi.useFakeTimers();
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);

    for (const reholdFailure of ["null", "capacity"] as const) {
      vi.clearAllMocks();
      let resolveDialog: (path: string | null) => void = () => undefined;
      vi.mocked(saveDialog).mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveDialog = resolve;
          })
      );
      let holdAttempt = 0;
      vi.mocked(invoke).mockImplementation(async (command: string) => {
        if (command === "hold_downloaded_media") {
          holdAttempt += 1;
          if (holdAttempt === 1) return 42;
          if (reholdFailure === "capacity") throw MEDIA_LEASE_CAPACITY_ERROR;
          return null;
        }
        if (command === "default_media_save_path") return "/downloads/default.png";
        if (command === "renew_downloaded_media_lease") {
          if (reholdFailure === "capacity") throw new Error("ipc failed");
          return false;
        }
        return undefined;
      });

      const savePromise = tauriLinkMediaPort.saveMediaFile(
        DOWNLOAD_REF,
        "media.png",
        null,
        accountTabId
      );
      // Attach rejection expectation before resolving the dialog so Vitest
      // never observes an unhandled rejection.
      const settled = expect(savePromise).rejects.toThrow(
        "managed media hold was lost before the copy"
      );
      await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
      resolveDialog("/downloads/chosen.png");
      await settled;

      expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());
      expect(invoke).toHaveBeenCalledWith("release_downloaded_media", {
        leaseId: 42,
        accountTabId
      });
    }
  });

  it("releases a late replacement hold that resolves after the save settles (#2605 F3)", async () => {
    vi.useFakeTimers();
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);
    let resolveDialog: (path: string | null) => void = () => undefined;
    vi.mocked(saveDialog).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveDialog = resolve;
        })
    );
    let resolveRehold: (lease: number | null) => void = () => undefined;
    let holdAttempt = 0;
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "hold_downloaded_media") {
        holdAttempt += 1;
        if (holdAttempt === 1) return 42;
        return new Promise<number | null>((resolve) => {
          resolveRehold = resolve;
        });
      }
      if (command === "default_media_save_path") return "/downloads/default.png";
      if (command === "renew_downloaded_media_lease") return false;
      return undefined;
    });

    const savePromise = tauriLinkMediaPort.saveMediaFile(
      DOWNLOAD_REF,
      "media.png",
      null,
      accountTabId
    );
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(holdAttempt).toBe(2);

    // Cancel the dialog while the replacement hold is still in flight.
    resolveDialog(null);
    await savePromise;
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", {
      leaseId: 42,
      accountTabId
    });
    expect(invoke).not.toHaveBeenCalledWith("release_downloaded_media", {
      leaseId: 77,
      accountTabId
    });

    // When the late replacement finally arrives, drop it immediately.
    resolveRehold(77);
    await vi.advanceTimersByTimeAsync(0);
    expect(invoke).toHaveBeenCalledWith("release_downloaded_media", {
      leaseId: 77,
      accountTabId
    });
  });

  it("waits for an in-flight re-hold before copying when the dialog is accepted during recovery (#2605 review B2)", async () => {
    vi.useFakeTimers();
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);

    for (const outcome of ["replacement", "refused"] as const) {
      vi.clearAllMocks();
      let resolveDialog: (path: string | null) => void = () => undefined;
      vi.mocked(saveDialog).mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveDialog = resolve;
          })
      );
      let resolveRehold: (lease: number | null) => void = () => undefined;
      let holdAttempt = 0;
      vi.mocked(invoke).mockImplementation(async (command: string) => {
        if (command === "hold_downloaded_media") {
          holdAttempt += 1;
          if (holdAttempt === 1) return 42;
          return new Promise<number | null>((resolve) => {
            resolveRehold = resolve;
          });
        }
        if (command === "default_media_save_path") return "/downloads/default.png";
        if (command === "renew_downloaded_media_lease") throw new Error("ipc timeout");
        return undefined;
      });

      const savePromise = tauriLinkMediaPort.saveMediaFile(
        DOWNLOAD_REF,
        "media.png",
        null,
        accountTabId
      );
      const settled =
        outcome === "refused"
          ? expect(savePromise).rejects.toThrow("managed media hold was lost before the copy")
          : savePromise;
      await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
      expect(holdAttempt).toBe(2);

      // Accept the dialog while the replacement hold is still pending.
      resolveDialog("/downloads/chosen.png");
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());

      resolveRehold(outcome === "replacement" ? 77 : null);
      await settled;

      if (outcome === "replacement") {
        expect(invoke).toHaveBeenCalledWith("save_downloaded_media", {
          sourceRef: DOWNLOAD_REF,
          destinationPath: "/downloads/chosen.png",
          accountTabId
        });
        expect(invoke).toHaveBeenLastCalledWith("release_downloaded_media", {
          leaseId: 77,
          accountTabId
        });
      } else {
        expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());
      }
      // The old lease was released before the replacement was requested.
      expect(invoke).toHaveBeenCalledWith("release_downloaded_media", {
        leaseId: 42,
        accountTabId
      });
    }
  });

  it("rechecks the selected tab after deferred recovery, immediately before the copy (#2605 review)", async () => {
    vi.useFakeTimers();
    const accountTabId = "account:alice";
    setRendererSelectedAccountTabId(accountTabId);
    let resolveDialog: (path: string | null) => void = () => undefined;
    vi.mocked(saveDialog).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveDialog = resolve;
        })
    );
    let resolveRehold: (lease: number | null) => void = () => undefined;
    let holdAttempt = 0;
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === "hold_downloaded_media") {
        holdAttempt += 1;
        if (holdAttempt === 1) return 42;
        return new Promise<number | null>((resolve) => {
          resolveRehold = resolve;
        });
      }
      if (command === "default_media_save_path") return "/downloads/default.png";
      if (command === "renew_downloaded_media_lease") throw new Error("ipc timeout");
      return undefined;
    });

    const settled = expect(
      tauriLinkMediaPort.saveMediaFile(DOWNLOAD_REF, "media.png", null, accountTabId)
    ).rejects.toThrow("account tab is no longer selected");
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(holdAttempt).toBe(2);

    // Accept Save while recovery is pending, then switch tabs before it settles.
    resolveDialog("/downloads/chosen.png");
    await vi.advanceTimersByTimeAsync(0);
    setRendererSelectedAccountTabId("account:bob");
    resolveRehold(77);
    await settled;

    expect(invoke).not.toHaveBeenCalledWith("save_downloaded_media", expect.anything());
    // The replacement lease is still released for the original tab.
    expect(invoke).toHaveBeenLastCalledWith("release_downloaded_media", {
      leaseId: 77,
      accountTabId
    });
  });
});
