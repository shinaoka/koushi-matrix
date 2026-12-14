import { useEffect, useState } from "react";
import { BarChart3, Check, Lock } from "lucide-react";

import type { TimelinePoll } from "../../domain/coreEvents";
import { t } from "../../i18n/messages";
import { ICON_SIZE } from "../../app/uiShared";

export interface PollBubbleProps {
  poll: TimelinePoll;
  canWrite: boolean;
  onCastVote: (optionIds: string[]) => void;
  onEndPoll: () => void;
}

/**
 * Pure presentation component for a Rust-projected MSC3381 poll (#50).
 *
 * All aggregation, vote counts, own-vote membership, winner selection,
 * disclosed/undisclosed visibility, and creator end permissions are owned by
 * Rust (`TimelinePoll`). React renders the DTO and dispatches typed commands.
 */
export function PollBubble({ poll, canWrite, onCastVote, onEndPoll }: PollBubbleProps) {
  const totalVotes = poll.totalVotes ?? 0;
  const votingAllowed = canWrite && poll.canVote;
  const endingAllowed = canWrite && poll.canEnd;
  const maxSelections = Math.max(1, poll.maxSelections);
  const ownVoteKey = poll.ownVoteOptionIds.join("\u0000");
  const [pendingSelection, setPendingSelection] = useState<string[]>(poll.ownVoteOptionIds);

  useEffect(() => {
    setPendingSelection(poll.ownVoteOptionIds);
    // Reset only when Rust's projected own votes change, not on unrelated renders.
  }, [ownVoteKey]);

  const handleOptionClick = (optionId: string) => {
    if (!votingAllowed) {
      return;
    }
    if (maxSelections <= 1) {
      onCastVote([optionId]);
      return;
    }
    const isSelected = pendingSelection.includes(optionId);
    const nextSelection = isSelected
      ? pendingSelection.filter((id) => id !== optionId)
      : pendingSelection.length < maxSelections
        ? [...pendingSelection, optionId]
        : null;
    // Ignore selections beyond maxSelections and never dispatch an empty vote.
    if (!nextSelection || nextSelection.length === 0) {
      return;
    }
    setPendingSelection(nextSelection);
    onCastVote(nextSelection);
  };

  return (
    <div
      className={`poll-bubble${poll.isEnded ? " is-ended" : ""}`}
      data-testid="poll-bubble"
      data-poll-kind={poll.kind}
      data-poll-ended={poll.isEnded ? "true" : "false"}
    >
      <div className="poll-bubble-header">
        <span className="poll-bubble-icon" aria-hidden="true">
          <BarChart3 size={ICON_SIZE.compact} />
        </span>
        <div className="poll-bubble-question" dir="auto">
          {poll.question}
        </div>
        {poll.isEnded ? (
          <span className="poll-badge poll-badge-ended">{t("poll.endedBadge")}</span>
        ) : poll.kind === "undisclosed" ? (
          <span className="poll-badge poll-badge-undisclosed">
            <Lock size={12} aria-hidden="true" />
            <span>{t("poll.undisclosedBadge")}</span>
          </span>
        ) : null}
      </div>

      <div className="poll-options" role="group" aria-label={poll.question}>
        {poll.options.map((option) => {
          const voteCount = option.voteCount ?? null;
          const showBar = poll.resultsVisible && voteCount !== null;
          const fillPercent =
            showBar && totalVotes > 0 ? Math.min(100, Math.round((voteCount / totalVotes) * 100)) : 0;

          return (
            <button
              key={option.id}
              type="button"
              className={`poll-option-button${option.votedByMe ? " is-selected" : ""}${option.isWinner ? " is-winner" : ""}`}
              aria-pressed={option.votedByMe}
              disabled={!votingAllowed}
              data-poll-option-id={option.id}
              data-poll-winner={option.isWinner ? "true" : undefined}
              onClick={() => handleOptionClick(option.id)}
            >
              {showBar ? (
                <span
                  className="poll-option-bar"
                  style={{ inlineSize: `${fillPercent}%` }}
                  aria-hidden="true"
                />
              ) : null}
              <span className="poll-option-content">
                <span className="poll-option-indicator" aria-hidden="true">
                  {option.votedByMe ? <Check size={12} /> : null}
                </span>
                <span className="poll-option-text" dir="auto">
                  {option.text}
                </span>
                {showBar ? (
                  <span className="poll-option-count" data-testid="poll-option-count">
                    {t(voteCount === 1 ? "poll.voteCountOne" : "poll.voteCountMany", {
                      count: voteCount
                    })}
                  </span>
                ) : null}
                {poll.isEnded && option.isWinner ? (
                  <span className="sr-only">{t("poll.winnerLabel")}</span>
                ) : null}
              </span>
            </button>
          );
        })}
      </div>

      <div className="poll-bubble-footer">
        <span className="poll-bubble-summary" data-testid="poll-summary">
          {!poll.resultsVisible
            ? t("poll.undisclosedNotice")
            : poll.isEnded
              ? t(
                  totalVotes === 1
                    ? "poll.finalResultsWithVotesOne"
                    : "poll.finalResultsWithVotesMany",
                  { count: totalVotes }
                )
              : t(totalVotes === 1 ? "poll.totalVotesOne" : "poll.totalVotesMany", {
                  count: totalVotes
                })}
        </span>
        {endingAllowed ? (
          <button
            type="button"
            className="poll-end-button"
            data-testid="poll-end-button"
            onClick={onEndPoll}
          >
            {t("poll.endAction")}
          </button>
        ) : null}
      </div>
    </div>
  );
}
