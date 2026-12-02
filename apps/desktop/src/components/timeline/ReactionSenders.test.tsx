// @vitest-environment jsdom

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ReactionSenders } from "./ReactionSenders";
import {
  PersonListPopover,
  personListBoundaryElement,
  type PersonListRow
} from "./PersonListPopover";
import type { ReactionSender } from "../../domain/coreEvents";

function senders(...labels: string[]): ReactionSender[] {
  return labels.map((label, index) => ({
    user_id: `@reactor-${index}:example.invalid`,
    display_label: label
  }));
}

function renderSenders({
  preview,
  totalCount = preview.length,
  currentUserId = "@reactor-0:example.invalid",
  onOpenProfile = vi.fn(),
  onClose = vi.fn()
}: {
  preview: ReactionSender[];
  totalCount?: number;
  currentUserId?: string;
  onOpenProfile?: (userId: string) => void;
  onClose?: () => void;
}) {
  const anchorRef = { current: document.createElement("span") };
  document.body.appendChild(anchorRef.current);
  const view = render(
    <ReactionSenders
      anchorRef={anchorRef}
      currentUserId={currentUserId}
      open
      profiles={{}}
      reactionLabel="🎉"
      senders={preview}
      totalCount={totalCount}
      onClose={onClose}
      onOpenProfile={onOpenProfile}
    />
  );
  return { ...view, anchorRef, onOpenProfile, onClose };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("ReactionSenders", () => {
  it("lists every reactor the preview names and marks the signed-in user", () => {
    renderSenders({
      preview: senders("Alice", "Bob", "Carol", "Dana", "Erin"),
      currentUserId: "@reactor-2:example.invalid"
    });

    const dialog = screen.getByRole("dialog", { name: "Reacted with 🎉" });
    const names = Array.from(dialog.querySelectorAll(".receipt-reader-name")).map(
      (name) => name.textContent
    );
    expect(names).toEqual(["Alice", "Bob", "Carol", "Dana", "Erin"]);
    // Only the signed-in user carries the marker.
    expect(
      Array.from(dialog.querySelectorAll(".reaction-sender-self")).map((marker) => marker.textContent)
    ).toEqual(["You"]);
    // A named group is complete, so there is no "more" row.
    expect(dialog.textContent).not.toContain("more");
  });

  it("says how many people the preview left out instead of pretending to list them", () => {
    renderSenders({ preview: senders("Alice", "Bob", "Carol"), totalCount: 60 });

    const dialog = screen.getByRole("dialog", { name: "Reacted with 🎉" });
    expect(dialog.textContent).toContain("57 more");
    expect(Array.from(dialog.querySelectorAll('[role="listitem"]'))).toHaveLength(3);
  });

  it("opens the focused person's profile and closes the list", async () => {
    const { onOpenProfile, onClose } = renderSenders({ preview: senders("Alice", "Bob") });

    const row = screen.getByRole("button", { name: "Bob" });
    fireEvent.click(row);

    expect(onOpenProfile).toHaveBeenCalledWith("@reactor-1:example.invalid");
    expect(onClose).toHaveBeenCalled();
  });

  it("moves a roving focus with the arrow keys and closes on Escape", async () => {
    const { onClose } = renderSenders({ preview: senders("Alice", "Bob", "Carol") });

    const rows = screen.getAllByRole("listitem");
    const buttons = screen.getAllByRole("button", { name: /Alice|Bob|Carol/ });
    // Exactly one row is in the tab order: the list is reachable once.
    expect(buttons.map((button) => button.tabIndex)).toEqual([0, -1, -1]);

    fireEvent.keyDown(rows[0], { key: "ArrowDown" });
    await waitFor(() => expect(document.activeElement).toBe(buttons[1]));
    fireEvent.keyDown(rows[1], { key: "End" });
    await waitFor(() => expect(document.activeElement).toBe(buttons[2]));
    fireEvent.keyDown(rows[2], { key: "ArrowUp" });
    await waitFor(() => expect(document.activeElement).toBe(buttons[1]));

    fireEvent.keyDown(rows[1], { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("caps the list to the room the resolver found so its last rows stay inside the window", async () => {
    // #2248: a reaction halfway down the pane leaves 294px above and 358px
    // below, neither enough for the popup's 420px. The pane (684px) holds it, so
    // the cap is the pane and the resolver clamps the box into it, across the
    // anchor, instead of letting it hang past the bottom edge.
    vi.stubGlobal("innerWidth", 1280);
    vi.stubGlobal("innerHeight", 800);
    const pane = document.createElement("div");
    pane.className = "main-pane";
    const anchor = document.createElement("span");
    pane.appendChild(anchor);
    document.body.appendChild(pane);
    const popupRect = new DOMRect(700, 0, 260, 420);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      function (this: HTMLElement) {
        if (this === anchor) return new DOMRect(600, 400, 20, 20);
        if (this === pane) return new DOMRect(0, 100, 1280, 684);
        if (this.classList.contains("receipt-tooltip")) return popupRect;
        return new DOMRect(0, 0, 0, 0);
      }
    );

    render(
      <ReactionSenders
        anchorRef={{ current: anchor }}
        currentUserId={null}
        open
        profiles={{}}
        reactionLabel="👍"
        senders={senders("Alice", "Bob", "Carol")}
        totalCount={62}
        onClose={vi.fn()}
      />
    );

    const dialog = screen.getByRole("dialog", { name: "Reacted with 👍" });
    await waitFor(() => expect(dialog.style.maxBlockSize).toBe("684px"));
    expect(dialog.style.top).toBe("364px");
    expect(dialog.style.overflowY).toBe("auto");
    expect(dialog.textContent).toContain("59 more");
    // The 420px box ends exactly on the pane's bottom edge and never past it.
    expect(Number.parseFloat(dialog.style.top) + popupRect.height).toBe(784);
    expect(Number.parseFloat(dialog.style.top)).toBeGreaterThanOrEqual(100);
  });

  it("grows the cap back when the busy popover receives its rows", async () => {
    // #2248 review: the resolver's `blockSize` is min(measured, room), so writing
    // it back as `max-block-size` made the popup measure its own cap. A list that
    // opened on its loading row stayed ~30px tall when the rows arrived; the cap
    // must come from the room instead, and the bottom must still land on the
    // pane's bottom edge.
    vi.stubGlobal("innerWidth", 1280);
    vi.stubGlobal("innerHeight", 800);
    const pane = document.createElement("div");
    pane.className = "main-pane";
    const anchor = document.createElement("span");
    pane.appendChild(anchor);
    document.body.appendChild(pane);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      function (this: HTMLElement) {
        if (this === anchor) return new DOMRect(600, 120, 20, 28);
        if (this === pane) return new DOMRect(0, 100, 1280, 684);
        if (this.classList.contains("receipt-tooltip")) {
          // Layout clips the box to `max-block-size` (it is overflow:auto), so
          // the next measurement can never see more than the applied cap.
          const applied = this.style.maxBlockSize.endsWith("px")
            ? Number.parseFloat(this.style.maxBlockSize)
            : 420;
          const rowCount = this.querySelectorAll(".receipt-reader-row").length;
          const contentBlock = rowCount === 0 ? 30 : 30 + rowCount * 200;
          return new DOMRect(700, 0, 260, Math.min(contentBlock, applied));
        }
        return new DOMRect(0, 0, 0, 0);
      }
    );
    const rows = (...names: string[]): PersonListRow[] =>
      names.map((name, index) => ({
        user_id: `@reactor-${index}:example.invalid`,
        display_name: name,
        initials: name[0],
        avatar: null
      }));
    const popover = (list: PersonListRow[], busy: boolean) => (
      <PersonListPopover
        anchorRef={{ current: anchor }}
        busy={busy}
        label="Reacted with 👍"
        loadingText="Loading"
        open
        overflowCount={Math.max(0, 62 - list.length)}
        overflowText={`${Math.max(0, 62 - list.length)} more`}
        resolveBoundaryElement={personListBoundaryElement}
        rows={list}
        totalCount={62}
        onClose={vi.fn()}
      />
    );
    const view = render(popover([], true));
    const dialog = screen.getByRole("dialog", { name: "Reacted with 👍" });
    // The loading row measures 30px, but the cap is already the pane (684px).
    await waitFor(() => expect(dialog.style.maxBlockSize).toBe("684px"));
    expect(dialog.style.top).toBe("154px");

    view.rerender(popover(rows("Alice", "Bob", "Carol"), false));

    await waitFor(() => expect(dialog.textContent).toContain("59 more"));
    expect(dialog.style.maxBlockSize).toBe("684px");
    // The content now fills the pane, so the box spans it from top to bottom.
    await waitFor(() => expect(dialog.style.top).toBe("100px"));
    expect(dialog.style.overflowY).toBe("auto");
    // The last rows and the "59 more" line stay reachable because the drawn box
    // ends exactly on the pane's bottom edge.
    expect(
      Number.parseFloat(dialog.style.top) +
        Number.parseFloat(dialog.style.maxBlockSize)
    ).toBe(784);
  });

  it("keeps the dialog reachable when the preview arrives without names", () => {
    renderSenders({ preview: [], totalCount: 7 });

    const dialog = screen.getByRole("dialog", { name: "Reacted with 🎉" });
    expect(dialog.textContent).toContain("7 more");
  });
});
