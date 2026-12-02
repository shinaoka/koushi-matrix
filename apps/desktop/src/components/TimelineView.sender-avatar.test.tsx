// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { setActiveLocaleProfile } from "../i18n/messages";
import { applyTimelineEvent, createTimelineStore } from "../domain/timelineStore";
import { TimelineStoreContext } from "./timelineStoreContext";
import { TimelineView } from "./TimelineView";
import { baseTransport, message, KEY } from "./timelineViewTestSupport";

afterEach(() => {
  cleanup();
  setActiveLocaleProfile("en", "none");
});

describe("TimelineView sender avatars", () => {
  test("messages a non-self sender from an accessible avatar button, but own avatar is inert", () => {
    const onStartDirectMessage = vi.fn();
    const onOpenSenderProfile = vi.fn();
    const store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key: KEY,
        generation: 1,
        items: [
          {
            ...message("$other", "From another person"),
            sender: "@other:example.invalid",
            sender_label: "Other Person"
          },
          {
            ...message("$own", "From me"),
            sender: "@me:example.invalid",
            sender_label: "Me"
          }
        ]
      }
    });

    render(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          timelineKey={KEY}
          roomId="!room:example.invalid"
          transport={baseTransport({})}
          onReply={vi.fn()}
          onOpenSenderProfile={onOpenSenderProfile}
          onStartDirectMessage={onStartDirectMessage}
          currentUserId="@me:example.invalid"
        />
      </TimelineStoreContext.Provider>
    );

    fireEvent.click(screen.getByRole("button", { name: "Message Other Person" }));
    expect(onStartDirectMessage).toHaveBeenCalledWith("@other:example.invalid", "Other Person");
    expect(screen.queryByRole("button", { name: "Message Me" })).toBeNull();
    expect(onOpenSenderProfile).not.toHaveBeenCalled();
  });

  test("keeps continuation sender profiles interactive outside compact density and matches typography", () => {
    const onOpenSenderProfile = vi.fn();
    const store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key: KEY,
        generation: 1,
        items: [
          { ...message("$one", "First"), sender: "@other:example.invalid", sender_label: "Other Person" },
          { ...message("$two", "Second"), sender: "@other:example.invalid", sender_label: "Other Person" }
        ]
      }
    });

    const { rerender } = render(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          timelineKey={KEY}
          roomId="!room:example.invalid"
          transport={baseTransport({})}
          onReply={vi.fn()}
          onOpenSenderProfile={onOpenSenderProfile}
          density="default"
        />
      </TimelineStoreContext.Provider>
    );

    const normalProfileButtons = screen.getAllByRole("button", {
      name: "Open profile for Other Person"
    });
    expect(normalProfileButtons).toHaveLength(2);
    expect(normalProfileButtons[0].classList.contains("sender-profile-button")).toBe(true);
    expect(normalProfileButtons[1].classList.contains("sender-profile-button")).toBe(true);
    fireEvent.click(normalProfileButtons[1]);
    expect(onOpenSenderProfile).toHaveBeenCalledWith("!room:example.invalid", "@other:example.invalid");

    rerender(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          timelineKey={KEY}
          roomId="!room:example.invalid"
          transport={baseTransport({})}
          onReply={vi.fn()}
          onOpenSenderProfile={onOpenSenderProfile}
          density="compact"
        />
      </TimelineStoreContext.Provider>
    );
    expect(screen.getAllByRole("button", { name: "Open profile for Other Person" })).toHaveLength(1);
    expect(screen.getAllByText("Other Person", { selector: "span.sender" })).toHaveLength(1);
  });

  // Issue #959: the thread pane renders the same senders as the room timeline,
  // so the sender name and avatar carry the same profile and direct-message
  // contract there. The presentation context never decides whether a sender has
  // a profile; the row's stable sender ID does.
  test.each(["room", "thread", "focused"] as const)(
    "opens the sender profile and messages the sender from the %s presentation context",
    (presentationContext) => {
      const onOpenSenderProfile = vi.fn();
      const onStartDirectMessage = vi.fn();
      const store = applyTimelineEvent(createTimelineStore(), {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [
            {
              ...message("$other", "From another person"),
              sender: "@other:example.invalid",
              sender_label: "Other Person"
            }
          ]
        }
      });

      render(
        <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
          <TimelineView
            timelineKey={KEY}
            roomId="!room:example.invalid"
            presentationContext={presentationContext}
            transport={baseTransport({})}
            onReply={vi.fn()}
            onOpenSenderProfile={onOpenSenderProfile}
            onStartDirectMessage={onStartDirectMessage}
            currentUserId="@me:example.invalid"
          />
        </TimelineStoreContext.Provider>
      );

      fireEvent.click(screen.getByRole("button", { name: "Open profile for Other Person" }));
      expect(onOpenSenderProfile).toHaveBeenCalledWith(
        "!room:example.invalid",
        "@other:example.invalid"
      );

      fireEvent.click(screen.getByRole("button", { name: "Message Other Person" }));
      expect(onStartDirectMessage).toHaveBeenCalledWith("@other:example.invalid", "Other Person");
    }
  );

  // #2215: Rust projects the Matrix account name (the user-id localpart) when a
  // sender has no display name. The row header and its fallback avatar use that
  // projected name, and Profile still targets the original Matrix ID.
  test("renders the projected account name on the sender header and fallback avatar", () => {
    const onOpenSenderProfile = vi.fn();
    const store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        request_id: null,
        key: KEY,
        generation: 1,
        items: [
          {
            ...message("$account-name", "From an unnamed sender"),
            sender: "@builder-bot:example.invalid",
            sender_label: "builder-bot"
          }
        ]
      }
    });

    const { container } = render(
      <TimelineStoreContext.Provider value={{ store, setStore: vi.fn() }}>
        <TimelineView
          timelineKey={KEY}
          roomId="!room:example.invalid"
          transport={baseTransport({})}
          onReply={vi.fn()}
          onOpenSenderProfile={onOpenSenderProfile}
        />
      </TimelineStoreContext.Provider>
    );

    expect(screen.getByText("builder-bot", { selector: ".sender" })).toBeTruthy();
    expect(container.querySelector(".avatar-fallback")?.textContent).toBe("B");
    expect(screen.queryByText("Unknown user")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Open profile for builder-bot" }));
    expect(onOpenSenderProfile).toHaveBeenCalledWith(
      "!room:example.invalid",
      "@builder-bot:example.invalid"
    );
  });
});
