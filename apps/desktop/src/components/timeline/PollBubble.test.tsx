// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { TimelinePoll } from "../../domain/coreEvents";
import { t } from "../../i18n/messages";
import { PollBubble } from "./PollBubble";

afterEach(() => {
  cleanup();
});

function makeDisclosedPoll(overrides: Partial<TimelinePoll> = {}): TimelinePoll {
  return {
    question: "Favorite tea?",
    kind: "disclosed",
    maxSelections: 1,
    options: [
      { id: "opt-1", text: "Sencha", voteCount: 2, votedByMe: true, isWinner: false },
      { id: "opt-2", text: "Hojicha", voteCount: 1, votedByMe: false, isWinner: false }
    ],
    ownVoteOptionIds: ["opt-1"],
    totalVotes: 3,
    resultsVisible: true,
    isEnded: false,
    hasBeenEdited: false,
    canVote: true,
    canEnd: true,
    ...overrides
  };
}

describe("PollBubble (#50)", () => {
  test("renders disclosed poll options, live tally, own vote, and dispatches vote without local mutation", () => {
    const onCastVote = vi.fn();
    const onEndPoll = vi.fn();
    render(
      <PollBubble
        poll={makeDisclosedPoll()}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={onEndPoll}
      />
    );

    expect(screen.getByText("Favorite tea?")).toBeTruthy();
    const option1 = screen.getByRole("button", { name: /Sencha/ });
    const option2 = screen.getByRole("button", { name: /Hojicha/ });
    expect(option1.getAttribute("aria-pressed")).toBe("true");
    expect(option2.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(option2);
    expect(onCastVote).toHaveBeenCalledWith(["opt-2"]);
    // React must not mutate tally locally before Rust projects the update.
    expect(option1.getAttribute("aria-pressed")).toBe("true");
    expect(option2.getAttribute("aria-pressed")).toBe("false");

    const endButton = screen.getByRole("button", { name: /End poll/i });
    fireEvent.click(endButton);
    expect(onEndPoll).toHaveBeenCalledTimes(1);
  });


  test("accumulates and toggles multiple selections up to maxSelections", () => {
    const onCastVote = vi.fn();
    render(
      <PollBubble
        poll={makeDisclosedPoll({
          maxSelections: 2,
          options: [
            { id: "opt-1", text: "Sencha", voteCount: 1, votedByMe: true, isWinner: false },
            { id: "opt-2", text: "Hojicha", voteCount: 0, votedByMe: false, isWinner: false },
            { id: "opt-3", text: "Matcha", voteCount: 0, votedByMe: false, isWinner: false }
          ],
          ownVoteOptionIds: ["opt-1"],
          totalVotes: 1
        })}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={vi.fn()}
      />
    );

    const option1 = screen.getByRole("button", { name: /Sencha/ });
    const option2 = screen.getByRole("button", { name: /Hojicha/ });
    const option3 = screen.getByRole("button", { name: /Matcha/ });

    // Second selection accumulates onto the Rust-projected own vote.
    fireEvent.click(option2);
    expect(onCastVote).toHaveBeenLastCalledWith(["opt-1", "opt-2"]);
    // Visual state remains Rust-owned until the projection updates.
    expect(option1.getAttribute("aria-pressed")).toBe("true");
    expect(option2.getAttribute("aria-pressed")).toBe("false");

    // Selecting beyond maxSelections is ignored.
    fireEvent.click(option3);
    expect(onCastVote).toHaveBeenCalledTimes(1);

    // Clicking a selected option toggles it off.
    fireEvent.click(option2);
    expect(onCastVote).toHaveBeenLastCalledWith(["opt-1"]);

    // An empty selection is not dispatched; Rust rejects empty votes.
    fireEvent.click(option1);
    expect(onCastVote).toHaveBeenCalledTimes(2);
  });

  test("keeps single-select voting dispatching only the clicked option", () => {
    const onCastVote = vi.fn();
    render(
      <PollBubble
        poll={makeDisclosedPoll({
          maxSelections: 1,
          ownVoteOptionIds: ["opt-1"]
        })}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={vi.fn()}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: /Sencha/ }));
    expect(onCastVote).toHaveBeenLastCalledWith(["opt-1"]);
    fireEvent.click(screen.getByRole("button", { name: /Hojicha/ }));
    expect(onCastVote).toHaveBeenLastCalledWith(["opt-2"]);
  });

  test("resets the pending multi-select selection when Rust projects updated own votes", () => {
    const onCastVote = vi.fn();
    const { rerender } = render(
      <PollBubble
        poll={makeDisclosedPoll({
          maxSelections: 2,
          options: [
            { id: "opt-1", text: "Sencha", voteCount: 1, votedByMe: true, isWinner: false },
            { id: "opt-2", text: "Hojicha", voteCount: 0, votedByMe: false, isWinner: false }
          ],
          ownVoteOptionIds: ["opt-1"],
          totalVotes: 1
        })}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={vi.fn()}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: /Hojicha/ }));
    expect(onCastVote).toHaveBeenLastCalledWith(["opt-1", "opt-2"]);

    rerender(
      <PollBubble
        poll={makeDisclosedPoll({
          maxSelections: 2,
          options: [
            { id: "opt-1", text: "Sencha", voteCount: 1, votedByMe: true, isWinner: false },
            { id: "opt-2", text: "Hojicha", voteCount: 1, votedByMe: true, isWinner: false }
          ],
          ownVoteOptionIds: ["opt-1", "opt-2"],
          totalVotes: 2
        })}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={vi.fn()}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: /Sencha/ }));
    expect(onCastVote).toHaveBeenLastCalledWith(["opt-2"]);
  });

  test("hides End poll for non-creators and hides counts while undisclosed poll is open", () => {
    const onCastVote = vi.fn();
    const onEndPoll = vi.fn();
    render(
      <PollBubble
        poll={makeDisclosedPoll({
          kind: "undisclosed",
          resultsVisible: false,
          totalVotes: undefined,
          canEnd: false,
          options: [
            { id: "opt-1", text: "Sencha", votedByMe: true, isWinner: false },
            { id: "opt-2", text: "Hojicha", votedByMe: false, isWinner: false }
          ]
        })}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={onEndPoll}
      />
    );

    expect(screen.queryByRole("button", { name: /End poll/i })).toBeNull();
    expect(screen.getByText(/Results will be shown after the poll ends/i)).toBeTruthy();
    expect(screen.queryByText(/3 votes/i)).toBeNull();
  });

  test("locks vote buttons and highlights winner when poll is ended", () => {
    const onCastVote = vi.fn();
    const onEndPoll = vi.fn();
    render(
      <PollBubble
        poll={makeDisclosedPoll({
          isEnded: true,
          canVote: false,
          canEnd: false,
          endedAtMs: 1_760_000_000_000,
          options: [
            { id: "opt-1", text: "Sencha", voteCount: 2, votedByMe: true, isWinner: true },
            { id: "opt-2", text: "Hojicha", voteCount: 1, votedByMe: false, isWinner: false }
          ]
        })}
        canWrite={true}
        onCastVote={onCastVote}
        onEndPoll={onEndPoll}
      />
    );

    const option1 = screen.getByRole("button", { name: /Sencha/ }) as HTMLButtonElement;
    const option2 = screen.getByRole("button", { name: /Hojicha/ }) as HTMLButtonElement;
    expect(option1.disabled).toBe(true);
    expect(option1.classList.contains("is-winner")).toBe(true);
    expect(option1.dataset.pollWinner).toBe("true");
    expect(option1.querySelector(".sr-only")?.textContent).toBe(t("poll.winnerLabel"));
    expect(
      screen.getByRole("button", { name: new RegExp(t("poll.winnerLabel")) })
    ).toBe(option1);
    expect(option2.classList.contains("is-winner")).toBe(false);
    expect(option2.dataset.pollWinner).toBeUndefined();
    expect(option2.querySelector(".sr-only")).toBeNull();
    expect(screen.queryByRole("button", { name: /End poll/i })).toBeNull();
    expect(screen.getByText(/Final results/i)).toBeTruthy();
  });

  test("does not render winner label while poll is still open", () => {
    render(
      <PollBubble
        poll={makeDisclosedPoll({
          isEnded: false,
          options: [
            { id: "opt-1", text: "Sencha", voteCount: 2, votedByMe: true, isWinner: true },
            { id: "opt-2", text: "Hojicha", voteCount: 1, votedByMe: false, isWinner: false }
          ]
        })}
        canWrite={true}
        onCastVote={vi.fn()}
        onEndPoll={vi.fn()}
      />
    );

    const option1 = screen.getByRole("button", { name: /Sencha/ });
    expect(option1.querySelector(".sr-only")).toBeNull();
    expect(screen.queryByText(t("poll.winnerLabel"))).toBeNull();
  });
});
