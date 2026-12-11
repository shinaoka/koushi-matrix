// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { PollCreatorDialog } from "./PollCreatorDialog";

afterEach(() => {
  cleanup();
});

describe("PollCreatorDialog (#50)", () => {
  test("ignores Escape during IME composition and closes on plain Escape", () => {
    const onClose = vi.fn();
    render(
      <PollCreatorDialog
        open={true}
        onClose={onClose}
        onSubmit={async () => undefined}
      />
    );

    const questionInput = screen.getByTestId("poll-question-input");
    questionInput.focus();

    // IME composing Escape must not close the dialog.
    fireEvent.keyDown(questionInput, { key: "Escape", isComposing: true });
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(questionInput, { key: "Escape", keyCode: 229 });
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.compositionStart(questionInput);
    fireEvent.keyDown(questionInput, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.compositionEnd(questionInput);

    // Plain Escape outside composition closes the dialog.
    fireEvent.keyDown(questionInput, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  test("preserves sibling input identity when removing a middle option row", () => {
    render(
      <PollCreatorDialog
        open={true}
        onClose={() => undefined}
        onSubmit={async () => undefined}
      />
    );

    fireEvent.click(screen.getByTestId("poll-add-option"));

    const option0 = screen.getByTestId("poll-option-input-0") as HTMLInputElement;
    const option1 = screen.getByTestId("poll-option-input-1") as HTMLInputElement;
    const option2 = screen.getByTestId("poll-option-input-2") as HTMLInputElement;

    fireEvent.change(option0, { target: { value: "Matcha" } });
    fireEvent.change(option1, { target: { value: "Sencha" } });
    fireEvent.change(option2, { target: { value: "Hojicha" } });

    option2.focus();
    expect(document.activeElement).toBe(option2);

    // Remove the middle option ("Sencha").
    const removeButtons = screen.getAllByRole("button", { name: /Remove option/i });
    expect(removeButtons).toHaveLength(3);
    fireEvent.click(removeButtons[1]);

    // Sequential testids stay intact, and the surviving third input keeps its
    // DOM element identity and focus instead of shifting onto the removed row's node.
    const remaining0 = screen.getByTestId("poll-option-input-0") as HTMLInputElement;
    const remaining1 = screen.getByTestId("poll-option-input-1") as HTMLInputElement;
    expect(screen.queryByTestId("poll-option-input-2")).toBeNull();
    expect(remaining0).toBe(option0);
    expect(remaining0.value).toBe("Matcha");
    expect(remaining1).toBe(option2);
    expect(remaining1.value).toBe("Hojicha");
    expect(document.activeElement).toBe(option2);
  });
});
