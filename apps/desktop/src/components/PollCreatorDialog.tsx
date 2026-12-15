import {
  type FormEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
  useCallback,
  useId,
  useRef,
  useState
} from "react";
import { Plus, Trash2, X } from "lucide-react";

import type { PollKind } from "../domain/coreEvents";
import { t } from "../i18n/messages";
import { ICON_SIZE } from "../app/uiShared";
import { FloatingLayer } from "./floatingLayer";
import { ImeSafeForm, ImeTextField } from "./ImeTextControl";
import { NativeModal } from "./ModalDialog";

const POLL_MIN_OPTIONS = 2;
const POLL_MAX_OPTIONS = 20;

const POLL_KIND_OPTIONS: ReadonlyArray<{
  value: PollKind;
  testId: string;
  labelKey: "poll.kindDisclosed" | "poll.kindUndisclosed";
}> = [
  { value: "disclosed", testId: "poll-kind-disclosed", labelKey: "poll.kindDisclosed" },
  { value: "undisclosed", testId: "poll-kind-undisclosed", labelKey: "poll.kindUndisclosed" }
];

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
 * menu (#50, #2468). Renders in a body-portaled top-layer native `<dialog>`
 * using the shared overlay styling and IME-safe primitives, with an internal
 * scroll region so growing options never shift the app shell.
 */
export function PollCreatorDialog({
  open,
  onClose,
  onSubmit,
  returnFocusRef
}: PollCreatorDialogProps) {
  if (!open) {
    return null;
  }
  return (
    <PollCreatorModal
      onClose={onClose}
      onSubmit={onSubmit}
      returnFocusRef={returnFocusRef}
    />
  );
}

function PollCreatorModal({
  onClose,
  onSubmit,
  returnFocusRef
}: Omit<PollCreatorDialogProps, "open">) {
  const titleId = useId();
  const questionId = useId();
  const maxSelectionsId = useId();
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
  const [maxSelections, setMaxSelections] = useState(1);
  const [submitting, setSubmitting] = useState(false);
  const questionInputRef = useRef<HTMLInputElement>(null);
  const kindOptionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const composingRef = useRef(false);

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

  const handleKindKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLButtonElement>, currentIndex: number) => {
      if (
        submitting ||
        event.defaultPrevented ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        composingRef.current ||
        event.nativeEvent.isComposing ||
        event.keyCode === 229 ||
        event.nativeEvent.keyCode === 229
      ) {
        return;
      }

      const count = POLL_KIND_OPTIONS.length;
      let nextIndex: number | null = null;
      switch (event.key) {
        case "ArrowDown":
        case "ArrowRight":
          nextIndex = (currentIndex + 1) % count;
          break;
        case "ArrowUp":
        case "ArrowLeft":
          nextIndex = (currentIndex - 1 + count) % count;
          break;
        case "Home":
          nextIndex = 0;
          break;
        case "End":
          nextIndex = count - 1;
          break;
        default:
          return;
      }

      event.preventDefault();
      const nextOption = POLL_KIND_OPTIONS[nextIndex];
      setKind(nextOption.value);
      kindOptionRefs.current[nextIndex]?.focus();
    },
    [submitting]
  );

  const selectedKindIndex = POLL_KIND_OPTIONS.findIndex((entry) => entry.value === kind);
  const activeKindIndex = selectedKindIndex >= 0 ? selectedKindIndex : 0;

  const trimmedQuestion = question.trim();
  const trimmedOptions = options.map((entry) => entry.value.trim()).filter(Boolean);
  const maxAllowedSelections = Math.max(1, trimmedOptions.length);
  const effectiveMaxSelections = Math.min(maxSelections, maxAllowedSelections);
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
        maxSelections: effectiveMaxSelections
      });
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <FloatingLayer>
      <NativeModal
        className="dialog-overlay"
        aria-labelledby={titleId}
        dismissible={!submitting}
        initialFocusRef={questionInputRef}
        returnFocusRef={returnFocusRef}
        onDismiss={onClose}
        onMouseDown={(event) => {
          if (event.target === event.currentTarget && !submitting) {
            event.preventDefault();
            onClose();
          }
        }}
      >
        <ImeSafeForm
          className="dialog-box poll-creator-dialog"
          data-testid="poll-creator-dialog"
          onSubmit={(event) => void handleSubmit(event)}
          onCompositionStart={() => {
            composingRef.current = true;
          }}
          onCompositionEnd={() => {
            composingRef.current = false;
          }}
        >
          <div className="dialog-title-row">
            <h2 id={titleId} className="dialog-title">
              {t("poll.dialogTitle")}
            </h2>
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

          <div className="poll-creator-body">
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
                {POLL_KIND_OPTIONS.map((option, index) => {
                  const isSelected = kind === option.value;
                  return (
                    <button
                      key={option.value}
                      ref={(node) => {
                        kindOptionRefs.current[index] = node;
                      }}
                      type="button"
                      role="radio"
                      aria-checked={isSelected}
                      tabIndex={index === activeKindIndex ? 0 : -1}
                      className={`poll-kind-option${isSelected ? " is-active" : ""}`}
                      disabled={submitting}
                      data-testid={option.testId}
                      onClick={() => setKind(option.value)}
                      onKeyDown={(event) => handleKindKeyDown(event, index)}
                    >
                      {t(option.labelKey)}
                    </button>
                  );
                })}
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

            <div className="poll-creator-field">
              <label htmlFor={maxSelectionsId}>{t("poll.maxSelectionsLabel")}</label>
              <select
                id={maxSelectionsId}
                className="poll-creator-input"
                value={effectiveMaxSelections}
                disabled={submitting}
                data-testid="poll-max-selections"
                onChange={(event) => setMaxSelections(Number(event.currentTarget.value))}
              >
                {Array.from({ length: maxAllowedSelections }, (_, index) => index + 1).map(
                  (count) => (
                    <option key={count} value={count}>
                      {count}
                    </option>
                  )
                )}
              </select>
            </div>
          </div>

          <div className="dialog-actions">
            <button
              type="button"
              className="dialog-button"
              disabled={submitting}
              onClick={onClose}
            >
              {t("action.cancel")}
            </button>
            <button
              type="submit"
              className="dialog-button is-primary"
              disabled={!canSubmit}
              data-testid="poll-create-submit"
            >
              {t("poll.createSubmit")}
            </button>
          </div>
        </ImeSafeForm>
      </NativeModal>
    </FloatingLayer>
  );
}
