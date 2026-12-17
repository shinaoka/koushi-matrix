// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { t } from "../../i18n/messages";
import type { MarkdownDocument } from "./MarkdownDocumentContext";
import { MarkdownDocumentPanel } from "./MarkdownDocumentPanel";
import {
  formatMarkdownBlockQuote,
  mergeDocumentQuoteIntoDraft
} from "./markdownDocumentQuote";
import {
  parseMarkdownDocument,
  renderFormattedBody,
  renderMarkdownDocument
} from "./TimelineMessageBody";

afterEach(() => {
  window.getSelection()?.removeAllRanges();
  cleanup();
});

const FIXTURE_DOCUMENT: MarkdownDocument = {
  filename: "plan.md",
  formatted: {
    html:
      '<h1 id="md-h0">Release plan</h1>' +
      "<p>Intro with <strong>bold</strong> and <code>code</code>.</p>" +
      '<h2 id="md-h1">Details</h2>' +
      "<table><thead><tr><th>Step</th><th>Owner</th></tr></thead>" +
      "<tbody><tr><td>Build</td><td>Ana</td></tr></tbody></table>" +
      '<pre><code class="language-rust">fn main() {}\n</code></pre>',
    plain_text: "Release plan\nIntro with bold and code.\nDetails\nStep Owner\nBuild Ana\nfn main() {}",
    code_blocks: [{ language: "rust", body: "fn main() {}\n" }]
  },
  blocks: [
    { index: 0, heading_path: [], quote_text: "Release plan" },
    { index: 1, heading_path: ["Release plan"], quote_text: "Intro with bold and code." },
    { index: 2, heading_path: ["Release plan"], quote_text: "Details" },
    { index: 3, heading_path: ["Release plan", "Details"], quote_text: "Step" },
    { index: 4, heading_path: ["Release plan", "Details"], quote_text: "Owner" },
    { index: 5, heading_path: ["Release plan", "Details"], quote_text: "Build" },
    { index: 6, heading_path: ["Release plan", "Details"], quote_text: "Ana" },
    { index: 7, heading_path: ["Release plan", "Details"], quote_text: "fn main() {}" }
  ],
  source: {
    roomId: "!room:example.invalid",
    eventId: "$file:example.invalid",
    permalink: "https://matrix.to/#/!room:example.invalid/%24file:example.invalid",
    hasThread: false
  }
};

function selectNodes(startNode: Node, startOffset: number, endNode: Node, endOffset: number) {
  const selection = window.getSelection();
  expect(selection).not.toBeNull();
  const range = document.createRange();
  range.setStart(startNode, startOffset);
  range.setEnd(endNode, endOffset);
  selection!.removeAllRanges();
  selection!.addRange(range);
  fireEvent(document, new Event("selectionchange"));
}

describe("MarkdownDocumentPanel quote-reply (#2097)", () => {
  it("formats a quote header with document name and enclosing headings when not the title", () => {
    expect(
      formatMarkdownBlockQuote("plan.md", {
        heading_path: [],
        quote_text: "Release plan"
      })
    ).toBe("> plan.md\n> Release plan\n\n");

    expect(
      formatMarkdownBlockQuote("plan.md", {
        heading_path: ["Release plan", "Details"],
        quote_text: "Build"
      })
    ).toBe("> plan.md — Release plan › Details\n> Build\n\n");
  });

  it("shows no Reply affordance when nothing is selected or when selection spans two blocks", () => {
    const onReplyToBlock = vi.fn();
    render(
      <MarkdownDocumentPanel
        document={FIXTURE_DOCUMENT}
        onCopyText={vi.fn()}
        onReplyToBlock={onReplyToBlock}
      />
    );

    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();

    const headingText = screen.getByRole("heading", { name: "Release plan" }).firstChild!;
    const paragraphText = screen.getByText(/Intro with/).firstChild!;
    selectNodes(headingText, 0, paragraphText, 5);

    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();
  });

  it("offers a keyboard-reachable Reply button for one selected paragraph and passes the formatted quote", () => {
    const onReplyToBlock = vi.fn();
    render(
      <MarkdownDocumentPanel
        document={FIXTURE_DOCUMENT}
        onCopyText={vi.fn()}
        onReplyToBlock={onReplyToBlock}
      />
    );

    const paragraph = screen.getByText(/Intro with/);
    selectNodes(paragraph.firstChild!, 0, paragraph.querySelector("strong")!.firstChild!, 4);

    const replyButton = screen.getByRole("button", {
      name: t("timeline.mediaDocumentReplyBlock")
    });
    expect(replyButton.tagName).toBe("BUTTON");
    expect(replyButton.tabIndex).toBeGreaterThanOrEqual(0);

    fireEvent.click(replyButton);

    expect(onReplyToBlock).toHaveBeenCalledTimes(1);
    expect(onReplyToBlock).toHaveBeenCalledWith(
      FIXTURE_DOCUMENT.source,
      FIXTURE_DOCUMENT.blocks![1],
      "> plan.md — Release plan\n> Intro with bold and code.\n\n"
    );
  });

  it("quotes a selected code block or table cell as plain text without HTML or Copy button label", () => {
    const onReplyToBlock = vi.fn();
    render(
      <MarkdownDocumentPanel
        document={FIXTURE_DOCUMENT}
        onCopyText={vi.fn()}
        onReplyToBlock={onReplyToBlock}
      />
    );

    const cell = screen.getByRole("cell", { name: "Build" });
    selectNodes(cell.firstChild!, 0, cell.firstChild!, 5);
    fireEvent.click(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    );
    expect(onReplyToBlock).toHaveBeenLastCalledWith(
      FIXTURE_DOCUMENT.source,
      FIXTURE_DOCUMENT.blocks![5],
      "> plan.md — Release plan › Details\n> Build\n\n"
    );

    const code = screen.getByText("fn main() {}");
    selectNodes(code.firstChild!, 0, code.firstChild!, 7);
    fireEvent.click(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    );
    expect(onReplyToBlock).toHaveBeenLastCalledWith(
      FIXTURE_DOCUMENT.source,
      FIXTURE_DOCUMENT.blocks![7],
      "> plan.md — Release plan › Details\n> fn main() {}\n\n"
    );
  });

  it("omits enclosing headings when quoting the title and preserves existing draft text when merging", () => {
    const onReplyToBlock = vi.fn();
    render(
      <MarkdownDocumentPanel
        document={FIXTURE_DOCUMENT}
        onCopyText={vi.fn()}
        onReplyToBlock={onReplyToBlock}
      />
    );

    const heading = screen.getByRole("heading", { name: "Release plan" });
    selectNodes(heading.firstChild!, 0, heading.firstChild!, 7);
    fireEvent.click(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    );
    expect(onReplyToBlock).toHaveBeenCalledWith(
      FIXTURE_DOCUMENT.source,
      FIXTURE_DOCUMENT.blocks![0],
      "> plan.md\n> Release plan\n\n"
    );

    expect(mergeDocumentQuoteIntoDraft("", "> plan.md\n> Release plan\n\n")).toBe(
      "> plan.md\n> Release plan\n\n"
    );
    expect(mergeDocumentQuoteIntoDraft("Already typing", "> plan.md\n> Release plan\n\n")).toBe(
      "Already typing\n\n> plan.md\n> Release plan\n\n"
    );
  });

  it("dismisses the Reply affordance on Escape and ignores selections inside the TOC", () => {
    render(
      <MarkdownDocumentPanel
        document={FIXTURE_DOCUMENT}
        onCopyText={vi.fn()}
        onReplyToBlock={vi.fn()}
      />
    );

    const tocButton = screen.getByRole("button", { name: "Details" });
    selectNodes(tocButton.firstChild!, 0, tocButton.firstChild!, 4);
    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();

    const paragraph = screen.getByText(/Intro with/);
    selectNodes(paragraph.firstChild!, 0, paragraph.firstChild!, 5);
    expect(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeTruthy();

    fireEvent.keyDown(document, { key: "Escape" });
    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();
  });

  it("keeps the Reply button mounted while keyboard-focused even if selection collapses, and preserves external selection on Escape when idle", () => {
    const onReplyToBlock = vi.fn();
    render(
      <div>
        <p data-testid="external-note">Outside document</p>
        <MarkdownDocumentPanel
          document={FIXTURE_DOCUMENT}
          onCopyText={vi.fn()}
          onReplyToBlock={onReplyToBlock}
        />
      </div>
    );

    // Pressing Escape when no document block is selected must not wipe unrelated selections.
    const externalText = screen.getByTestId("external-note").firstChild!;
    selectNodes(externalText, 0, externalText, 7);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(window.getSelection()?.toString()).toBe("Outside");

    // Moving keyboard focus to the Reply button keeps it alive even if the browser collapses selection.
    const paragraph = screen.getByText(/Intro with/);
    selectNodes(paragraph.firstChild!, 0, paragraph.firstChild!, 5);
    const replyButton = screen.getByRole("button", {
      name: t("timeline.mediaDocumentReplyBlock")
    });
    replyButton.focus();
    window.getSelection()?.removeAllRanges();
    fireEvent(document, new Event("selectionchange"));
    expect(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBe(replyButton);

    // Blurring the button with no active block selection dismisses the affordance.
    fireEvent.blur(replyButton);
    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();
  });

  it("restores focus to the document body and prevents default when Escape dismisses a focused Reply button", () => {
    render(
      <MarkdownDocumentPanel
        document={FIXTURE_DOCUMENT}
        onCopyText={vi.fn()}
        onReplyToBlock={vi.fn()}
      />
    );

    const paragraph = screen.getByText(/Intro with/);
    selectNodes(paragraph.firstChild!, 0, paragraph.firstChild!, 5);
    const replyButton = screen.getByRole("button", {
      name: t("timeline.mediaDocumentReplyBlock")
    });
    replyButton.focus();
    expect(document.activeElement).toBe(replyButton);

    const escapeEvent = new KeyboardEvent("keydown", {
      key: "Escape",
      bubbles: true,
      cancelable: true
    });
    fireEvent(document, escapeEvent);
    expect(escapeEvent.defaultPrevented).toBe(true);
    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();
    expect(document.activeElement).toBe(
      screen.getByTestId("markdown-document").querySelector(".markdown-document-body")
    );
  });

  it("does not walk out of a nested list onto the parent tight list item when selecting nested list endpoints", () => {
    const onReplyToBlock = vi.fn();
    const nestedListDoc: MarkdownDocument = {
      filename: "list.md",
      formatted: {
        html:
          '<h1 id="md-h0">Plan</h1>' +
          "<ul><li>Parent<ul><li>Child A</li><li>Child B</li></ul></li></ul>",
        plain_text: "Plan\nParent\nChild A\nChild B",
        code_blocks: []
      },
      blocks: [
        { index: 0, heading_path: [], quote_text: "Plan" },
        { index: 1, heading_path: ["Plan"], quote_text: "Parent" },
        { index: 2, heading_path: ["Plan"], quote_text: "Child A" },
        { index: 3, heading_path: ["Plan"], quote_text: "Child B" }
      ],
      source: FIXTURE_DOCUMENT.source
    };

    render(
      <MarkdownDocumentPanel
        document={nestedListDoc}
        onCopyText={vi.fn()}
        onReplyToBlock={onReplyToBlock}
      />
    );

    const nestedUl = screen
      .getByTestId("markdown-document")
      .querySelector("li > ul");
    expect(nestedUl).not.toBeNull();

    // Selecting across child list items with endpoints on the nested <ul> must not match the parent <li>.
    selectNodes(nestedUl!, 0, nestedUl!, 2);
    expect(
      screen.queryByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    ).toBeNull();

    // Selecting text inside Child A matches Child A cleanly.
    const childA = screen.getByText("Child A");
    selectNodes(childA.firstChild!, 0, childA.firstChild!, 7);
    fireEvent.click(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    );
    expect(onReplyToBlock).toHaveBeenLastCalledWith(
      nestedListDoc.source,
      nestedListDoc.blocks![2],
      "> list.md — Plan\n> Child A\n\n"
    );

    // Selecting text inside Parent matches Parent cleanly.
    const parentLi = nestedUl!.parentElement!;
    selectNodes(parentLi.firstChild!, 0, parentLi.firstChild!, 6);
    fireEvent.click(
      screen.getByRole("button", { name: t("timeline.mediaDocumentReplyBlock") })
    );
    expect(onReplyToBlock).toHaveBeenLastCalledWith(
      nestedListDoc.source,
      nestedListDoc.blocks![1],
      "> list.md — Plan\n> Parent\n\n"
    );
  });

  it("omits data-md-block attributes in MESSAGE_DIALECT and card previews without markQuotableBlocks", () => {
    const messageRender = render(
      <div>
        {renderFormattedBody(
          FIXTURE_DOCUMENT.formatted,
          [],
          false,
          vi.fn(),
          [],
          { revealed: new Set(), reveal: vi.fn() },
          undefined
        )}
      </div>
    );
    expect(messageRender.container.querySelectorAll("[data-md-block]").length).toBe(0);
    messageRender.unmount();

    const parsed = parseMarkdownDocument(FIXTURE_DOCUMENT.formatted);
    const previewRender = render(
      <div>
        {renderMarkdownDocument(parsed, FIXTURE_DOCUMENT.formatted, vi.fn(), {
          maxBlocks: 4,
          flattenLinks: true
        })}
      </div>
    );
    expect(previewRender.container.querySelectorAll("[data-md-block]").length).toBe(0);
    previewRender.unmount();

    const fullDocRender = render(
      <div>
        {renderMarkdownDocument(parsed, FIXTURE_DOCUMENT.formatted, vi.fn(), {
          markQuotableBlocks: true
        })}
      </div>
    );
    expect(fullDocRender.container.querySelectorAll("[data-md-block]").length).toBe(8);
  });
});
