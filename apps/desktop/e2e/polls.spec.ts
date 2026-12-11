/**
 * Headless DOM-tier spec: MSC3381 polls (#50 Phase B).
 *
 * Drives the mounted desktop App through the typed Tauri transport mock:
 *  - Composer "+" → "Create poll" opens the IME-safe modal (question, up to 20
 *    options, disclosed/undisclosed), submitting dispatches `start_poll`,
 *  - Poll bubble renders Rust-projected options, live tally, and creator-only
 *    "End poll"; clicking a vote option dispatches `cast_poll_vote` without
 *    mutating counts locally until Rust pushes `ItemsUpdated`,
 *  - Clicking "End poll" dispatches `end_poll`; once Rust pushes `isEnded: true`,
 *    buttons lock, winner highlights, and "End poll" hides; non-creator polls
 *    never show "End poll".
 */

import { expect, test } from "@playwright/test";
import type { TimelinePoll } from "../src/domain/coreEvents";
import { t } from "../src/i18n/messages";
import {
  gotoReadyShell,
  HARNESS_ROOM_ID,
  seedTimelineItems
} from "./support/basicOperations";

const POLL_EVENT_ID = "$poll-dom-1:example.invalid";
const OTHER_POLL_EVENT_ID = "$poll-dom-2:example.invalid";

function makePollItem(eventId: string, poll: TimelinePoll, sender = "@alice:example.invalid") {
  return {
    id: { Event: { event_id: eventId } },
    sender,
    sender_label: sender === "@alice:example.invalid" ? "Alice" : "Bob",
    body: poll.question,
    timestamp_ms: 1_760_000_000_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: null,
    poll,
    reactions: [],
    can_edit: false,
    can_redact: sender === "@alice:example.invalid",
    can_react: true,
    is_redacted: false,
    is_hidden: false,
    is_edited: false
  };
}

test("composer + creates poll, vote updates only from Rust projection, and creator ends poll", async ({
  page
}) => {
  await gotoReadyShell(page);

  // 1. Open Composer "+" → "Create poll", add a 3rd option, choose undisclosed, submit.
  await page.evaluate(() => {
    window.__harness.clearInvocations();
  });
  await page.getByTestId("composer-plus-button").click();
  await page.getByTestId("composer-create-poll-item").click();
  await expect(page.getByTestId("poll-creator-dialog")).toBeVisible();

  await page.getByTestId("poll-question-input").fill("Synthetic lunch choice?");
  await page.getByTestId("poll-option-input-0").fill("Ramen");
  await page.getByTestId("poll-option-input-1").fill("Sushi");
  await page.getByTestId("poll-add-option").click();
  await page.getByTestId("poll-option-input-2").fill("Udon");
  await page.getByTestId("poll-kind-undisclosed").click();
  await page.getByTestId("poll-create-submit").click();

  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("start_poll")))
    .toEqual([
      {
        command: "start_poll",
        args: {
          roomId: HARNESS_ROOM_ID,
          question: "Synthetic lunch choice?",
          options: ["Ramen", "Sushi", "Udon"],
          kind: "undisclosed",
          maxSelections: 1
        }
      }
    ]);
  await expect(page.getByTestId("poll-creator-dialog")).toBeHidden();

  // 2. Seed two Rust-projected polls (creator disclosed + non-creator undisclosed).
  const openDisclosed: TimelinePoll = {
    question: "Synthetic tea?",
    kind: "disclosed",
    maxSelections: 1,
    options: [
      { id: "opt-1", text: "Sencha", voteCount: 0, votedByMe: false, isWinner: false },
      { id: "opt-2", text: "Hojicha", voteCount: 0, votedByMe: false, isWinner: false }
    ],
    ownVoteOptionIds: [],
    totalVotes: 0,
    resultsVisible: true,
    isEnded: false,
    hasBeenEdited: false,
    canVote: true,
    canEnd: true
  };
  const nonCreatorUndisclosed: TimelinePoll = {
    question: "Bob's closed poll?",
    kind: "undisclosed",
    maxSelections: 1,
    options: [
      { id: "b-1", text: "Yes", votedByMe: false, isWinner: false },
      { id: "b-2", text: "No", votedByMe: false, isWinner: false }
    ],
    ownVoteOptionIds: [],
    resultsVisible: false,
    isEnded: false,
    hasBeenEdited: false,
    canVote: true,
    canEnd: false
  };
  await seedTimelineItems(page, [
    makePollItem(POLL_EVENT_ID, openDisclosed),
    makePollItem(OTHER_POLL_EVENT_ID, nonCreatorUndisclosed, "@bob:example.invalid")
  ]);

  const ownRow = page.locator(`[data-item-id="${POLL_EVENT_ID}"]`);
  const bobRow = page.locator(`[data-item-id="${OTHER_POLL_EVENT_ID}"]`);
  await expect(ownRow.getByTestId("poll-bubble")).toBeVisible();
  await expect(ownRow.getByTestId("poll-end-button")).toBeVisible();
  await expect(bobRow.getByTestId("poll-end-button")).toHaveCount(0);
  await expect(bobRow.getByTestId("poll-summary")).toContainText(t("poll.undisclosedNotice"));

  // 3. Click vote option -> dispatches cast_poll_vote, count stays 0 until Rust updates.
  await ownRow.locator('[data-poll-option-id="opt-2"]').click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("cast_poll_vote")))
    .toEqual([
      {
        command: "cast_poll_vote",
        args: {
          roomId: HARNESS_ROOM_ID,
          pollEventId: POLL_EVENT_ID,
          optionIds: ["opt-2"]
        }
      }
    ]);
  await expect(ownRow.locator('[data-poll-option-id="opt-2"]')).toHaveAttribute(
    "aria-pressed",
    "false"
  );

  // Push Rust-projected vote update.
  const votedPoll: TimelinePoll = {
    ...openDisclosed,
    options: [
      { id: "opt-1", text: "Sencha", voteCount: 0, votedByMe: false, isWinner: false },
      { id: "opt-2", text: "Hojicha", voteCount: 1, votedByMe: true, isWinner: false }
    ],
    ownVoteOptionIds: ["opt-2"],
    totalVotes: 1
  };
  await seedTimelineItems(page, [
    makePollItem(POLL_EVENT_ID, votedPoll),
    makePollItem(OTHER_POLL_EVENT_ID, nonCreatorUndisclosed, "@bob:example.invalid")
  ]);
  await expect(ownRow.locator('[data-poll-option-id="opt-2"]')).toHaveAttribute(
    "aria-pressed",
    "true"
  );
  await expect(ownRow.getByTestId("poll-summary")).toContainText("1 vote");

  // 4. Creator clicks End poll -> dispatches end_poll; Rust ended projection locks votes.
  await ownRow.getByTestId("poll-end-button").click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("end_poll")))
    .toEqual([
      {
        command: "end_poll",
        args: {
          roomId: HARNESS_ROOM_ID,
          pollEventId: POLL_EVENT_ID
        }
      }
    ]);

  const endedPoll: TimelinePoll = {
    ...votedPoll,
    isEnded: true,
    endedAtMs: 1_760_000_050_000,
    canVote: false,
    canEnd: false,
    options: [
      { id: "opt-1", text: "Sencha", voteCount: 0, votedByMe: false, isWinner: false },
      { id: "opt-2", text: "Hojicha", voteCount: 1, votedByMe: true, isWinner: true }
    ]
  };
  await seedTimelineItems(page, [
    makePollItem(POLL_EVENT_ID, endedPoll),
    makePollItem(OTHER_POLL_EVENT_ID, nonCreatorUndisclosed, "@bob:example.invalid")
  ]);
  await expect(ownRow.locator('[data-poll-option-id="opt-1"]')).toBeDisabled();
  await expect(ownRow.locator('[data-poll-option-id="opt-2"]')).toHaveAttribute(
    "data-poll-winner",
    "true"
  );
  await expect(ownRow.getByTestId("poll-end-button")).toHaveCount(0);
  await expect(ownRow.getByTestId("poll-summary")).toContainText("Final results");
});
