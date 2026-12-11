import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type { CoreEventPayload, TimelinePoll } from "./coreEvents";

const goldenCoreEvents: {
  timelineInitialPoll: Record<string, unknown>;
  timelinePollStarted: Record<string, unknown>;
  timelinePollVoteCast: Record<string, unknown>;
  timelinePollEnded: Record<string, unknown>;
  operationFailedPollAlreadyEnded: Record<string, unknown>;
} = JSON.parse(
  readFileSync(new URL("./coreEvents.generated.json", import.meta.url), "utf8")
);

describe("polls wire contract (#50)", () => {
  test("TimelinePoll TypeScript mirror matches Rust-serialized golden TimelineItem.poll", () => {
    const expectedPoll: TimelinePoll = {
      question: "Synthetic poll question?",
      kind: "disclosed",
      maxSelections: 1,
      options: [
        {
          id: "opt-a",
          text: "Option A",
          voteCount: 2,
          votedByMe: true,
          isWinner: false
        },
        {
          id: "opt-b",
          text: "Option B",
          voteCount: 1,
          votedByMe: false,
          isWinner: false
        }
      ],
      ownVoteOptionIds: ["opt-a"],
      totalVotes: 3,
      resultsVisible: true,
      isEnded: false,
      hasBeenEdited: false,
      canVote: true,
      canEnd: true
    };

    const event = goldenCoreEvents.timelineInitialPoll as {
      event?: { InitialItems?: { items?: Array<{ poll?: unknown }> } };
    };
    const actualPoll = event.event?.InitialItems?.items?.[0]?.poll;
    expect(actualPoll).toEqual(expectedPoll);
  });

  test("CoreEvent TypeScript mirror matches Rust-serialized poll lifecycle events", () => {
    const key = {
      account_key: "@u:example.test",
      kind: { Room: { room_id: "!r:example.test" } }
    } as const;
    const request_id = { connection_id: 3, sequence: 7 };

    const startedMirror: CoreEventPayload = {
      kind: "Timeline",
      event: {
        PollStarted: {
          request_id,
          key,
          event_id: "$poll-start:example.test"
        }
      }
    };
    const votedMirror: CoreEventPayload = {
      kind: "Timeline",
      event: {
        PollVoteCast: {
          request_id,
          key,
          poll_event_id: "$poll-start:example.test",
          event_id: "$poll-vote:example.test"
        }
      }
    };
    const endedMirror: CoreEventPayload = {
      kind: "Timeline",
      event: {
        PollEnded: {
          request_id,
          key,
          poll_event_id: "$poll-start:example.test",
          event_id: "$poll-end:example.test"
        }
      }
    };
    const failedMirror: CoreEventPayload = {
      kind: "OperationFailed",
      request_id,
      failure: {
        TimelineOperationFailed: {
          kind: "PollAlreadyEnded"
        }
      }
    };

    expect(goldenCoreEvents.timelinePollStarted).toEqual(startedMirror);
    expect(goldenCoreEvents.timelinePollVoteCast).toEqual(votedMirror);
    expect(goldenCoreEvents.timelinePollEnded).toEqual(endedMirror);
    expect(goldenCoreEvents.operationFailedPollAlreadyEnded).toEqual(failedMirror);
  });
});
