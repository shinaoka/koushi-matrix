// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopSnapshot, ScheduledSendItem } from "../domain/types";
import { readyDesktopSnapshotFixture } from "../test/desktopApiFixture";
import { formatScheduledSendTime } from "../app/uiShared";
import { t } from "../i18n/messages";
import { ContextualRightPanel } from "./rightPanel";
import { plainBodyFromDocument } from "../domain/composerDocument";

type PanelProps = Parameters<typeof ContextualRightPanel>[0];

const ALPHA_ROOM_ID = "!room-alpha:example.invalid";

function scheduledItem(overrides: Partial<ScheduledSendItem>): ScheduledSendItem {
  return {
    scheduled_id: "scheduled-1",
    room_id: ALPHA_ROOM_ID,
    body: "First preview",
    send_at_ms: Date.UTC(2030, 0, 1, 12, 0),
    handle: { kind: "local" },
    ...overrides
  };
}

function openSnapshot(items: ScheduledSendItem[]): DesktopSnapshot {
  const snapshot = readyDesktopSnapshotFixture();
  snapshot.state.ui.scheduled_sends_list = {
    kind: "open",
    scope: { kind: "space", space_id: "!space-alpha:example.invalid" },
    capability: "serverDelayedEvents",
    items
  };
  return snapshot;
}

function headingLabel(): string {
  const heading = document.querySelector(".scheduled-messages-delivery-summary");
  expect(heading).not.toBeNull();
  return heading!.textContent ?? "";
}

function panelProps(overrides: Partial<PanelProps> = {}): PanelProps {
  return {
    activeRoom: null,
    activeSpace: null,
    activeSpaceName: "Synthetic Workspace",
    isRecoveryBusy: false,
    composerReadOnly: false,
    mode: "scheduledMessages" as const,
    recoverySecretFilled: false,
    recoverySecretInputRef: { current: null },
    snapshot: openSnapshot([]),
    searchQuery: "",
    searchResults: [],
    onCloseThread: vi.fn(),
    onClosePanel: vi.fn(),
    onOpenThread: vi.fn(),
    onOpenFiles: vi.fn(),
    onRefreshFilesView: vi.fn(),
    onPaginateThreadsList: vi.fn(),
    onOpenRecovery: vi.fn(),
    onRecoverySecretPresenceChange: vi.fn(),
    onReply: vi.fn(),
    onResultSelect: vi.fn(),
    onSubmitRecovery: vi.fn(),
    onAcceptVerification: vi.fn(),
    onBootstrapCrossSigning: vi.fn(),
    onCancelVerification: vi.fn(),
    onConfirmSasVerification: vi.fn(),
    onExportRoomKeys: vi.fn(),
    onImportRoomKeys: vi.fn(),
    onBootstrapSecureBackup: vi.fn(),
    onChangeSecureBackupPassphrase: vi.fn(),
    onEnableKeyBackup: vi.fn(),
    onResetIdentity: vi.fn(),
    onCancelIdentityReset: vi.fn(),
    onSubmitIdentityResetOAuth: vi.fn(),
    onSubmitIdentityResetPassword: vi.fn(),
    onProbeLocalEncryption: vi.fn(),
    onResetLocalData: vi.fn(),
    onThreadComposerDocumentChange: vi.fn(),
    onThreadReplySend: vi.fn(),
    ...overrides
  } as unknown as PanelProps;
}

afterEach(() => {
  cleanup();
});

describe("scheduled messages right panel", () => {
  it("renders an always-visible empty state and closes the panel", () => {
    const onClosePanel = vi.fn();
    render(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([]),
          onClosePanel
        })}
      />
    );

    expect(screen.getByText(t("scheduled.title"))).toBeTruthy();
    expect(screen.getByText(t("scheduled.panelEmpty"))).toBeTruthy();
    expect(screen.queryByRole("list")).toBeNull();

    fireEvent.click(
      screen.getByRole("button", { name: t("action.close", { title: t("scheduled.title") }) })
    );
    expect(onClosePanel).toHaveBeenCalledTimes(1);
  });

  it("renders the Rust-projected order, time, preview, room label and thread flag", () => {
    const older = scheduledItem({
      scheduled_id: "scheduled-1",
      body: "First preview",
      send_at_ms: Date.UTC(2030, 0, 1, 12, 0)
    });
    const threaded = scheduledItem({
      scheduled_id: "scheduled-2",
      body: "Second preview",
      send_at_ms: Date.UTC(2030, 0, 1, 9, 0),
      thread_root_event_id: "$root:example.invalid"
    });
    render(
      <ContextualRightPanel
        {...panelProps({
          // Deliberately not chronological: the panel renders whatever Rust
          // projected and must not re-sort it.
          snapshot: openSnapshot([older, threaded])
        })}
      />
    );

    const items = screen.getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(within(items[0]!).getByText("First preview")).toBeTruthy();
    expect(within(items[1]!).getByText("Second preview")).toBeTruthy();
    expect(within(items[0]!).getByText(formatScheduledSendTime(older.send_at_ms))).toBeTruthy();
    expect(within(items[1]!).getByText(formatScheduledSendTime(threaded.send_at_ms))).toBeTruthy();
    expect(within(items[0]!).getByText("synthetic-room")).toBeTruthy();
    expect(within(items[1]!).getByText("synthetic-room")).toBeTruthy();
    expect(within(items[0]!).queryByText(t("scheduled.threadReply"))).toBeNull();
    expect(within(items[1]!).getByText(t("scheduled.threadReply"))).toBeTruthy();
  });

  it("isolates the destination direction and separates the thread marker", () => {
    const threaded = scheduledItem({
      scheduled_id: "scheduled-threaded",
      thread_root_event_id: "$root:example.invalid"
    });
    render(
      <ContextualRightPanel
        {...panelProps({ snapshot: openSnapshot([threaded]) })}
      />
    );

    // Remote/user text: the room label must isolate its direction at the UI
    // boundary so a bidi room name cannot reorder the surrounding metadata.
    const destination = screen.getByText("synthetic-room");
    expect(destination.getAttribute("dir")).toBe("auto");
    expect(destination.className).toContain("scheduled-message-room");

    const context = destination.closest(".scheduled-message-context");
    expect(context).not.toBeNull();
    const separator = context!.querySelector<HTMLElement>(".scheduled-message-separator");
    expect(separator).not.toBeNull();
    expect(separator!.getAttribute("aria-hidden")).toBe("true");
    const thread = context!.querySelector<HTMLElement>(".scheduled-message-thread");
    expect(thread).not.toBeNull();
    // The separator sits between the destination and the thread marker.
    expect(destination.compareDocumentPosition(separator!)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING
    );
    expect(separator!.compareDocumentPosition(thread!)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  // #1993: the account capability follows the latest schedule operation, so it
  // cannot say how a single reservation will be delivered. Each entry carries its
  // own handle, and a list that mixes paths says so instead of presenting one
  // path as the guarantee for all of them.
  it("labels each entry with its own delivery path and marks a mixed list", () => {
    const local = scheduledItem({ scheduled_id: "local-1", handle: { kind: "local" } });
    const server = scheduledItem({
      scheduled_id: "server-1",
      handle: { kind: "server", delay_id: "synthetic-delay" }
    });
    const snapshot = openSnapshot([local, server]);
    // The latest operation was a server schedule, which is exactly the state the
    // issue describes: a local reservation under a server capability.
    snapshot.state.ui.scheduled_sends_list = {
      kind: "open",
      scope: { kind: "home" },
      capability: "serverDelayedEvents",
      items: [local, server]
    };
    render(<ContextualRightPanel {...panelProps({ snapshot })} />);

    const items = screen.getAllByRole("listitem");
    expect(within(items[0]!).getByText(t("scheduled.localFallback"))).toBeTruthy();
    expect(within(items[1]!).getByText(t("scheduled.serverDelayedEvents"))).toBeTruthy();
    expect(within(items[0]!).queryByText(t("scheduled.serverDelayedEvents"))).toBeNull();
    expect(within(items[1]!).queryByText(t("scheduled.localFallback"))).toBeNull();
    // The heading names the mix, and the local guarantee stays visible because a
    // reservation in this list depends on the running app.
    expect(screen.getByText(t("scheduled.mixedDelivery"))).toBeTruthy();
    expect(screen.getByText(t("scheduled.localFallbackNotice"))).toBeTruthy();
  });

  it("keeps one heading label when every entry uses the same delivery path", () => {
    const server = scheduledItem({
      scheduled_id: "server-1",
      handle: { kind: "server", delay_id: "synthetic-delay" }
    });
    const snapshot = openSnapshot([server, { ...server, scheduled_id: "server-2" }]);
    render(<ContextualRightPanel {...panelProps({ snapshot })} />);

    // Scoped to the heading, not counted across the document: the rows carry the
    // same words, and the heading must still be there for a single-path list.
    expect(screen.queryByText(t("scheduled.mixedDelivery"))).toBeNull();
    expect(headingLabel()).toBe(t("scheduled.serverDelayedEvents"));
    for (const item of screen.getAllByRole("listitem")) {
      expect(within(item).getByText(t("scheduled.serverDelayedEvents"))).toBeTruthy();
    }
    expect(screen.queryByText(t("scheduled.localFallbackNotice"))).toBeNull();

    // A purely local list keeps the label and the running-app guarantee.
    const local = scheduledItem({ scheduled_id: "local-1", handle: { kind: "local" } });
    cleanup();
    render(
      <ContextualRightPanel
        {...panelProps({ snapshot: openSnapshot([local, { ...local, scheduled_id: "local-2" }]) })}
      />
    );
    expect(screen.queryByText(t("scheduled.mixedDelivery"))).toBeNull();
    expect(headingLabel()).toBe(t("scheduled.localFallback"));
    for (const item of screen.getAllByRole("listitem")) {
      expect(within(item).getByText(t("scheduled.localFallback"))).toBeTruthy();
    }
    expect(screen.getByText(t("scheduled.localFallbackNotice"))).toBeTruthy();
  });

  it("reads the panel's own projected items, not a selected room's handles", () => {
    const snapshot = openSnapshot([scheduledItem({ handle: { kind: "server", delay_id: "d" } })]);
    snapshot.state.ui.timeline.scheduled_send_capability = "serverDelayedEvents";
    snapshot.state.ui.timeline.scheduled_sends = [
      scheduledItem({ handle: { kind: "local" } })
    ];
    render(<ContextualRightPanel {...panelProps({ snapshot })} />);

    const items = screen.getAllByRole("listitem");
    expect(within(items[0]!).getByText(t("scheduled.serverDelayedEvents"))).toBeTruthy();
    expect(screen.queryByText(t("scheduled.localFallback"))).toBeNull();
  });

  it("shows the app math-formatting setting in the panel editor's switch", () => {
    const snapshot = openSnapshot([scheduledItem({})]);
    // App-scoped, not account-scoped: the panel editor reads the same value as
    // the main composer.
    snapshot.state.domain.settings.values.composer.math_mode = false;
    render(<ContextualRightPanel {...panelProps({ snapshot })} />);

    fireEvent.click(screen.getByRole("button", { name: t("scheduled.edit") }));

    // #1903: the panel mounts the list, so it has to hand over the setting;
    // without it the editor falls back to its "on" default.
    const mathSwitch = screen.getByRole("switch", { name: t("composer.mathModeOff") });
    expect(mathSwitch.getAttribute("aria-checked")).toBe("false");
  });

  it("toggles the app-scoped setting from the panel editor and follows it back", () => {
    const onUpdateSettings = vi.fn();
    const snapshot = openSnapshot([scheduledItem({})]);
    snapshot.state.domain.settings.values.composer.math_mode = false;
    const { rerender } = render(
      <ContextualRightPanel {...panelProps({ snapshot, onUpdateSettings })} />
    );

    fireEvent.click(screen.getByRole("button", { name: t("scheduled.edit") }));
    fireEvent.click(screen.getByRole("switch", { name: /math formatting/i }));

    // The same app-scoped patch the main composer sends (#1244): one setting,
    // not a second copy inside the panel.
    expect(onUpdateSettings).toHaveBeenCalledTimes(1);
    expect(onUpdateSettings).toHaveBeenCalledWith({
      scope: "app",
      composer: { ...snapshot.state.domain.settings.values.composer, math_mode: true }
    });

    // Re-rendering from the patched value moves the panel's switch (the
    // mounted-App test in e2e/scheduled-messages-panel.spec.ts covers the main
    // composer's switch moving with it).
    const patched = openSnapshot([scheduledItem({})]);
    patched.state.domain.settings.values.composer.math_mode = true;
    rerender(<ContextualRightPanel {...panelProps({ snapshot: patched, onUpdateSettings })} />);
    expect(
      screen.getByRole("switch", { name: t("composer.mathModeOn") }).getAttribute("aria-checked")
    ).toBe("true");
  });

  it("forwards cancel and reschedule to the account-bound handlers", () => {
    const onCancelScheduledSend = vi.fn();
    const onRescheduleScheduledSend = vi.fn();
    render(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([scheduledItem({})]),
          onCancelScheduledSend,
          onRescheduleScheduledSend
        })}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: t("scheduled.cancel") }));
    expect(onCancelScheduledSend).toHaveBeenCalledWith("scheduled-1");

    fireEvent.click(screen.getByRole("button", { name: t("scheduled.edit") }));
    const body = screen.getByRole("textbox", { name: t("scheduled.bodyInput") });
    body.textContent = "Edited body";
    fireEvent.input(body);
    fireEvent.click(screen.getByRole("button", { name: t("scheduled.save") }));
    expect(onRescheduleScheduledSend).toHaveBeenCalledWith(
      "scheduled-1",
      expect.anything(),
      expect.any(Number)
    );
    expect(
      plainBodyFromDocument(onRescheduleScheduledSend.mock.calls[0][1])
    ).toBe("Edited body");
  });
});

// #1983: the read-only lock closes the composer body, so the panel's editor must
// not open a second, editable box for the same send, and a save must not reach
// the reschedule command either.
describe("scheduled messages sending lock (#1983)", () => {
  it("does not open the editor while sending is locked", () => {
    const onRescheduleScheduledSend = vi.fn();
    render(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([scheduledItem({})]),
          composerReadOnly: true,
          onRescheduleScheduledSend
        })}
      />
    );

    const edit = screen.getByRole("button", { name: t("scheduled.edit") });
    expect((edit as HTMLButtonElement).disabled).toBe(true);
    // The reason the control is unavailable, not just an inert button.
    expect(screen.getByText(t("composer.sendBlockedSecureBackup"))).toBeTruthy();

    fireEvent.click(edit);
    expect(screen.queryByRole("textbox", { name: t("scheduled.bodyInput") })).toBeNull();
    expect(screen.queryByLabelText(t("scheduled.timeInput"))).toBeNull();
    expect(onRescheduleScheduledSend).not.toHaveBeenCalled();
  });

  it("drops an already-open editor when the lock arrives", () => {
    const onRescheduleScheduledSend = vi.fn();
    const { rerender } = render(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([scheduledItem({})]),
          onRescheduleScheduledSend
        })}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: t("scheduled.edit") }));
    const body = screen.getByRole("textbox", { name: t("scheduled.bodyInput") });
    body.textContent = "Edited while locked";
    fireEvent.input(body);
    fireEvent.change(screen.getByLabelText(t("scheduled.timeInput")), {
      target: { value: "2031-02-03T04:05" }
    });

    // The lock arrives while the editor is open: the box and the time field go
    // away with it, so neither can be changed, and nothing is saved.
    rerender(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([scheduledItem({})]),
          composerReadOnly: true,
          onRescheduleScheduledSend
        })}
      />
    );
    expect(screen.queryByRole("textbox", { name: t("scheduled.bodyInput") })).toBeNull();
    expect(screen.queryByLabelText(t("scheduled.timeInput"))).toBeNull();
    expect(onRescheduleScheduledSend).not.toHaveBeenCalled();
  });

  it("edits normally again once the lock is released", () => {
    const onRescheduleScheduledSend = vi.fn();
    const { rerender } = render(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([scheduledItem({})]),
          composerReadOnly: true,
          onRescheduleScheduledSend
        })}
      />
    );

    rerender(
      <ContextualRightPanel
        {...panelProps({
          snapshot: openSnapshot([scheduledItem({})]),
          composerReadOnly: false,
          onRescheduleScheduledSend
        })}
      />
    );

    const edit = screen.getByRole("button", { name: t("scheduled.edit") });
    expect((edit as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByText(t("composer.sendBlockedSecureBackup"))).toBeNull();

    fireEvent.click(edit);
    const body = screen.getByRole("textbox", { name: t("scheduled.bodyInput") });
    body.textContent = "Edited after unlock";
    fireEvent.input(body);
    fireEvent.click(screen.getByRole("button", { name: t("scheduled.save") }));
    expect(onRescheduleScheduledSend).toHaveBeenCalledWith(
      "scheduled-1",
      expect.anything(),
      expect.any(Number)
    );
    expect(
      plainBodyFromDocument(onRescheduleScheduledSend.mock.calls[0][1])
    ).toBe("Edited after unlock");
  });
});
