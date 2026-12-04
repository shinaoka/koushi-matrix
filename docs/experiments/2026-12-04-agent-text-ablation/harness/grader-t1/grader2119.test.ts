import { describe, expect, it } from "vitest";
import { filePreviewKind, isMarkdownAttachment } from "./filePreview";
import { fileTypeCategory } from "./fileTypeCategory";

// Hidden acceptance tests for issue #2119, written from the issue text only.
describe("grader 2119 acceptance", () => {
  for (const name of ["notes.markdown", "PLAN.MARKDOWN", "Read.Me.Markdown"]) {
    for (const mime of ["application/octet-stream", null, "text/plain", ""]) {
      it(`${name} + ${String(mime)} reaches the document path`, () => {
        expect(isMarkdownAttachment(name, mime)).toBe(true);
        expect(filePreviewKind(fileTypeCategory(name, mime, "File"))).toBe("text");
      });
    }
  }
  it("keeps .md working", () => {
    expect(filePreviewKind(fileTypeCategory("notes.md", "text/markdown", "File"))).toBe("text");
    expect(filePreviewKind(fileTypeCategory("notes.md", null, "File"))).toBe("text");
    expect(isMarkdownAttachment("notes.md", "application/octet-stream")).toBe(true);
  });
  it("does not invent documents", () => {
    expect(filePreviewKind(fileTypeCategory("notes.zzz", "application/octet-stream", "File"))).toBe("none");
    expect(isMarkdownAttachment("notes.zzz", "application/octet-stream")).toBe(false);
    expect(isMarkdownAttachment("notes.markdown.bak", null)).toBe(false);
    expect(isMarkdownAttachment("notes.txt", "text/plain")).toBe(false);
  });
  it("leaves other categories alone", () => {
    expect(fileTypeCategory("paper.pdf", "application/pdf", "File")).toBe("pdf");
    expect(fileTypeCategory("photo.png", "image/png", "File")).toBe("image");
    expect(fileTypeCategory("a.zip", null, "File")).toBe("archive");
    expect(fileTypeCategory("x.txt", null, "File")).toBe("text");
    expect(fileTypeCategory("blob", "application/octet-stream", "File")).toBe("other");
  });
});
