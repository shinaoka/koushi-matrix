import {
  type FormEvent,
  type RefObject,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState
} from "react";
import { Plus, Trash2, X } from "lucide-react";

import type { PollKind } from "../domain/coreEvents";
import { t } from "../i18n/messages";
import { ICON_SIZE } from "../app/uiShared";
import { ImeSafeForm, ImeTextField } from "./ImeTextControl";

const POLL_MIN_OPTIONS = 2;
const POLL_MAX_OPTIONS = 20;

interface PollOptionRow {
  id: number;
  value: string;
}

export interface StartPollPayload {
  question: string;
  options: string[];
  kind: PollKind;
  maxSelections: number;
}

export interface PollCreatorDialogProps {
  open: boolean;
  onClose: () => void;
  onSubmit: (payload: StartPollPayload) => Promise<void>;
  returnFocusRef?: RefObject<HTMLElement | null>;
}

/**
 * Ephemeral form dialog for authoring an MSC3381 poll from the composer "+"
 * menu (#50). Uses shared IME-safe primitives and submits a typed `start_poll`
 * command without synthesizing timeline items locally.
 */
export function PollCreatorDialog({
  open,
  onClose,
  onSubmit,
  returnFocusRef
}: PollCreatorDialogProps) {
  const titleId = useId();
  const questionId = useId();
  const nextOptionIdRef = useRef(0);
  const createOptionRow = useCallback((): PollOptionRow => {
    const id = nextOptionIdRef.current;
    nextOptionIdRef.current += 1;
    return { id, value: "" };
  }, []);
  const [question, setQuestion] = useState("");
  const [options, setOptions] = useState<PollOptionRow[]>(() => [
    createOptionRow(),
    createOptionRow()
  ]);
  const [kind, setKind] = useState<PollKind>("disclosed");
  const [submitting, setSubmitting] = useState(false);
  const questionInputRef = useRef<HTMLInputElement>(null);
  const composingRef = useRef(false);
  const wasOpenRef = useRef(false);
  const previousFocusRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) {
      if (wasOpenRef.current) {
        wasOpenRef.current = false;
        composingRef.current = false;
        const target = returnFocusRef?.current ?? previousFocusRef.current;
        previousFocusRef.current = null;
        if (target?.isConnected) {
          target.focus();
        }
      }
      return;
    }
    wasOpenRef.current = true;
    composingRef.current = false;
    previousFocusRef.current =
      typeof document !== "undefined" && document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    setQuestion("");
    setOptions([createOptionRow(), createOptionRow()]);
    setKind("disclosed");
    setSubmitting(false);
    const frame = requestAnimationFrame(() => {
      questionInputRef.current?.focus();
    });
    return () => cancelAnimationFrame(frame);
  }, [createOptionRow, open, returnFocusRef]);

  useEffect(() => {
    if (!open) {
      return;
    }
    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !submitting &&
        !event.defaultPrevented &&
        !composingRef.current &&
        !event.isComposing &&
        event.keyCode !== 229
      ) {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [open, onClose, submitting]);

  const handleOptionChange = useCallback((id: number, value: string) => {
    setOptions((prev) => prev.map((entry) => (entry.id === id ? { ...entry, value } : entry)));
  }, []);

  const handleAddOption = useCallback(() => {
    setOptions((prev) => (prev.length < POLL_MAX_OPTIONS ? [...prev, createOptionRow()] : prev));
  }, [createOptionRow]);

  const handleRemoveOption = useCallback((id: number) => {
    setOptions((prev) =>
      prev.length > POLL_MIN_OPTIONS ? prev.filter((entry) => entry.id !== id) : prev
    );
  }, []);

  if (!open) {
    return null;
  }

  const trimmedQuestion = question.trim();
  const trimmedOptions = options.map((entry) => entry.value.trim()).filter(Boolean);
  const canSubmit =
    !submitting &&
    trimmedQuestion.length > 0 &&
    trimmedOptions.length >= POLL_MIN_OPTIONS &&
    trimmedOptions.length <= POLL_MAX_OPTIONS;

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!canSubmit) {
      return;
    }
    setSubmitting(true);
    try {
      await onSubmit({
        question: trimmedQuestion,
        options: trimmedOptions,
        kind,
        maxSelections: 1
      });
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !submitting) {
          event.preventDefault();
          onClose();
        }
      }}
    >
      <div
        className="modal-card poll-creator-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="poll-creator-dialog"
        onCompositionStart={() => {
          composingRef.current = true;
        }}
        onCompositionEnd={() => {
          composingRef.current = false;
        }}
      >
        <div className="modal-header">
          <h2 id={titleId}>{t("poll.dialogTitle")}</h2>
          <button
            type="button"
            className="icon-button"
            aria-label={t("action.close")}
            disabled={submitting}
            onClick={onClose}
          >
            <X size={ICON_SIZE.control} />
          </button>
        </div>

        <ImeSafeForm className="poll-creator-form" onSubmit={(event) => void handleSubmit(event)}>
          <div className="poll-creator-field">
            <label htmlFor={questionId}>{t("poll.questionLabel")}</label>
            <ImeTextField
              ref={questionInputRef}
              id={questionId}
              className="poll-creator-input"
              value={question}
              placeholder={t("poll.questionPlaceholder")}
              disabled={submitting}
              data-testid="poll-question-input"
              onChange={(event) => setQuestion(event.currentTarget.value)}
            />
          </div>

          <div className="poll-creator-field">
            <span className="poll-creator-label">{t("poll.kindLabel")}</span>
            <div className="poll-kind-group" role="radiogroup" aria-label={t("poll.kindLabel")}>
              <button
                type="button"
                role="radio"
                aria-checked={kind === "disclosed"}
                className={`poll-kind-option${kind === "disclosed" ? " is-active" : ""}`}
                disabled={submitting}
                data-testid="poll-kind-disclosed"
                onClick={() => setKind("disclosed")}
              >
                {t("poll.kindDisclosed")}
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={kind === "undisclosed"}
                className={`poll-kind-option${kind === "undisclosed" ? " is-active" : ""}`}
                disabled={submitting}
                data-testid="poll-kind-undisclosed"
                onClick={() => setKind("undisclosed")}
              >
                {t("poll.kindUndisclosed")}
              </button>
            </div>
          </div>

          <div className="poll-creator-field">
            <span className="poll-creator-label">{t("poll.optionsLabel")}</span>
            <div className="poll-creator-options">
              {options.map((option, index) => (
                <div key={option.id} className="poll-creator-option-row">
                  <ImeTextField
                    className="poll-creator-input"
                    value={option.value}
                    placeholder={t("poll.optionPlaceholder", { index: index + 1 })}
                    aria-label={t("poll.optionPlaceholder", { index: index + 1 })}
                    disabled={submitting}
                    data-testid={`poll-option-input-${index}`}
                    onChange={(event) => handleOptionChange(option.id, event.currentTarget.value)}
                  />
                  {options.length > POLL_MIN_OPTIONS ? (
                    <button
                      type="button"
                      className="icon-button"
                      aria-label={t("poll.removeOption", { index: index + 1 })}
                      disabled={submitting}
                      onClick={() => handleRemoveOption(option.id)}
                    >
                      <Trash2 size={ICON_SIZE.compact} />
                    </button>
                  ) : null}
                </div>
              ))}
            </div>
            {options.length < POLL_MAX_OPTIONS ? (
              <button
                type="button"
                className="poll-add-option-button"
                disabled={submitting}
                data-testid="poll-add-option"
                onClick={handleAddOption}
              >
                <Plus size={ICON_SIZE.compact} aria-hidden="true" />
                <span>{t("poll.addOption")}</span>
              </button>
            ) : null}
          </div>

          <div className="modal-actions">
            <button
              type="button"
              className="secondary-button"
              disabled={submitting}
              onClick={onClose}
            >
              {t("action.cancel")}
            </button>
            <button
              type="submit"
              className="primary-button"
              disabled={!canSubmit}
              data-testid="poll-create-submit"
            >
              {t("poll.createSubmit")}
            </button>
          </div>
        </ImeSafeForm>
      </div>
    </div>
  );
}
