// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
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


  test("lets the creator choose a maximum number of selections and sends it", async () => {
    const onSubmit = vi.fn(async () => undefined);
    render(
      <PollCreatorDialog
        open={true}
        onClose={vi.fn()}
        onSubmit={onSubmit}
      />
    );

    fireEvent.change(screen.getByTestId("poll-question-input"), {
      target: { value: "Synthetic lunch choice?" }
    });
    fireEvent.change(screen.getByTestId("poll-option-input-0"), {
      target: { value: "Ramen" }
    });
    fireEvent.change(screen.getByTestId("poll-option-input-1"), {
      target: { value: "Sushi" }
    });
    fireEvent.click(screen.getByTestId("poll-add-option"));
    fireEvent.change(screen.getByTestId("poll-option-input-2"), {
      target: { value: "Udon" }
    });

    const maxSelections = screen.getByTestId("poll-max-selections") as HTMLSelectElement;
    expect(maxSelections.value).toBe("1");
    fireEvent.change(maxSelections, { target: { value: "3" } });
    expect(maxSelections.value).toBe("3");

    fireEvent.click(screen.getByTestId("poll-create-submit"));
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith({
        question: "Synthetic lunch choice?",
        options: ["Ramen", "Sushi", "Udon"],
        kind: "disclosed",
        maxSelections: 3
      })
    );
  });

  test("clamps the maximum number of selections to the filled option count", async () => {
    const onSubmit = vi.fn(async () => undefined);
    render(
      <PollCreatorDialog
        open={true}
        onClose={vi.fn()}
        onSubmit={onSubmit}
      />
    );

    fireEvent.change(screen.getByTestId("poll-question-input"), {
      target: { value: "Synthetic lunch choice?" }
    });
    fireEvent.change(screen.getByTestId("poll-option-input-0"), {
      target: { value: "Ramen" }
    });
    fireEvent.change(screen.getByTestId("poll-option-input-1"), {
      target: { value: "Sushi" }
    });
    fireEvent.click(screen.getByTestId("poll-add-option"));
    fireEvent.change(screen.getByTestId("poll-option-input-2"), {
      target: { value: "Udon" }
    });

    const maxSelections = screen.getByTestId("poll-max-selections") as HTMLSelectElement;
    fireEvent.change(maxSelections, { target: { value: "3" } });
    // Clearing the third option leaves only two filled options.
    fireEvent.change(screen.getByTestId("poll-option-input-2"), {
      target: { value: "" }
    });
    expect(maxSelections.value).toBe("2");

    fireEvent.click(screen.getByTestId("poll-create-submit"));
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith({
        question: "Synthetic lunch choice?",
        options: ["Ramen", "Sushi"],
        kind: "disclosed",
        maxSelections: 2
      })
    );
  });

  test("supports roving tabIndex, Arrow/Home/End navigation, and IME guard on poll kind radiogroup", () => {
    render(
      <PollCreatorDialog
        open={true}
        onClose={() => undefined}
        onSubmit={async () => undefined}
      />
    );

    const disclosed = screen.getByTestId("poll-kind-disclosed");
    const undisclosed = screen.getByTestId("poll-kind-undisclosed");

    // Initial state: disclosed is checked with tabIndex 0; undisclosed has tabIndex -1.
    expect(disclosed.getAttribute("aria-checked")).toBe("true");
    expect(disclosed.tabIndex).toBe(0);
    expect(undisclosed.getAttribute("aria-checked")).toBe("false");
    expect(undisclosed.tabIndex).toBe(-1);

    disclosed.focus();
    expect(document.activeElement).toBe(disclosed);

    // ArrowDown moves focus and selection to undisclosed.
    fireEvent.keyDown(disclosed, { key: "ArrowDown" });
    expect(document.activeElement).toBe(undisclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("false");
    expect(disclosed.tabIndex).toBe(-1);
    expect(undisclosed.getAttribute("aria-checked")).toBe("true");
    expect(undisclosed.tabIndex).toBe(0);

    // ArrowRight wraps back to disclosed.
    fireEvent.keyDown(undisclosed, { key: "ArrowRight" });
    expect(document.activeElement).toBe(disclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("true");
    expect(disclosed.tabIndex).toBe(0);
    expect(undisclosed.getAttribute("aria-checked")).toBe("false");
    expect(undisclosed.tabIndex).toBe(-1);

    // ArrowUp wraps to undisclosed.
    fireEvent.keyDown(disclosed, { key: "ArrowUp" });
    expect(document.activeElement).toBe(undisclosed);
    expect(undisclosed.getAttribute("aria-checked")).toBe("true");
    expect(undisclosed.tabIndex).toBe(0);

    // ArrowLeft moves back to disclosed.
    fireEvent.keyDown(undisclosed, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(disclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("true");
    expect(disclosed.tabIndex).toBe(0);

    // End selects last option; Home selects first option.
    fireEvent.keyDown(disclosed, { key: "End" });
    expect(document.activeElement).toBe(undisclosed);
    expect(undisclosed.getAttribute("aria-checked")).toBe("true");
    expect(undisclosed.tabIndex).toBe(0);

    fireEvent.keyDown(undisclosed, { key: "Home" });
    expect(document.activeElement).toBe(disclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("true");
    expect(disclosed.tabIndex).toBe(0);

    // IME composition must suppress arrow/Home/End navigation.
    fireEvent.keyDown(disclosed, { key: "ArrowDown", isComposing: true });
    expect(document.activeElement).toBe(disclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("true");

    fireEvent.keyDown(disclosed, { key: "ArrowRight", keyCode: 229 });
    expect(document.activeElement).toBe(disclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("true");

    fireEvent.compositionStart(disclosed);
    fireEvent.keyDown(disclosed, { key: "End" });
    expect(document.activeElement).toBe(disclosed);
    expect(disclosed.getAttribute("aria-checked")).toBe("true");
    fireEvent.compositionEnd(disclosed);

    // After composition ends, navigation works again.
    fireEvent.keyDown(disclosed, { key: "ArrowDown" });
    expect(document.activeElement).toBe(undisclosed);
    expect(undisclosed.getAttribute("aria-checked")).toBe("true");
    expect(undisclosed.tabIndex).toBe(0);
    expect(disclosed.tabIndex).toBe(-1);
  });
});
