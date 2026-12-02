import type { TimelineMediaKind } from "../../domain/coreEvents";

// #1784: presentation-only grouping for the file card's type tile. It picks an
// icon and tint; it never decides a Matrix command or download behavior.
export type FileTypeCategory =
  | "spreadsheet"
  | "document"
  | "slides"
  | "pdf"
  | "archive"
  | "image"
  | "audio"
  | "video"
  | "text"
  | "other";

/**
 * #1784/#2097: everything the shell knows about one filename extension.
 * `category` picks the card's tile; `markdownDocument` marks the spellings the
 * document renderer draws. This is the shell's only extension table, so the tile
 * and the document path can never disagree about a spelling.
 */
interface ExtensionFacts {
  category: FileTypeCategory;
  markdownDocument?: boolean;
}

const EXTENSION_FACTS: Record<string, ExtensionFacts> = {
  xls: { category: "spreadsheet" },
  xlsx: { category: "spreadsheet" },
  xlsm: { category: "spreadsheet" },
  csv: { category: "spreadsheet" },
  tsv: { category: "spreadsheet" },
  ods: { category: "spreadsheet" },
  numbers: { category: "spreadsheet" },
  doc: { category: "document" },
  docx: { category: "document" },
  odt: { category: "document" },
  rtf: { category: "document" },
  pages: { category: "document" },
  ppt: { category: "slides" },
  pptx: { category: "slides" },
  odp: { category: "slides" },
  key: { category: "slides" },
  pdf: { category: "pdf" },
  zip: { category: "archive" },
  rar: { category: "archive" },
  "7z": { category: "archive" },
  tar: { category: "archive" },
  gz: { category: "archive" },
  tgz: { category: "archive" },
  bz2: { category: "archive" },
  xz: { category: "archive" },
  zst: { category: "archive" },
  png: { category: "image" },
  jpg: { category: "image" },
  jpeg: { category: "image" },
  gif: { category: "image" },
  webp: { category: "image" },
  heic: { category: "image" },
  svg: { category: "image" },
  bmp: { category: "image" },
  mp3: { category: "audio" },
  m4a: { category: "audio" },
  aac: { category: "audio" },
  wav: { category: "audio" },
  flac: { category: "audio" },
  ogg: { category: "audio" },
  opus: { category: "audio" },
  mp4: { category: "video" },
  m4v: { category: "video" },
  mov: { category: "video" },
  mkv: { category: "video" },
  webm: { category: "video" },
  avi: { category: "video" },
  txt: { category: "text" },
  md: { category: "text", markdownDocument: true },
  markdown: { category: "text", markdownDocument: true },
  log: { category: "text" },
  json: { category: "text" },
  yaml: { category: "text" },
  yml: { category: "text" },
  toml: { category: "text" },
  xml: { category: "text" },
  html: { category: "text" },
  css: { category: "text" },
  js: { category: "text" },
  ts: { category: "text" },
  tsx: { category: "text" },
  py: { category: "text" },
  rs: { category: "text" },
  go: { category: "text" },
  c: { category: "text" },
  h: { category: "text" },
  cpp: { category: "text" },
  java: { category: "text" },
  sh: { category: "text" },
  tex: { category: "text" },
  typ: { category: "text" }
};

/** The MIME types that themselves name a Markdown document (#2097). */
const MARKDOWN_MIME_TYPES = new Set(["text/markdown", "text/x-markdown"]);

function normalizedMimeType(mimetype: string | null): string {
  return (mimetype ?? "").split(";")[0]!.trim().toLowerCase();
}

function extensionFacts(filename: string): ExtensionFacts | null {
  const dot = filename.lastIndexOf(".");
  // A leading dot (".hidden") names the file, not its type.
  if (dot <= 0 || dot === filename.length - 1) {
    return null;
  }
  return EXTENSION_FACTS[filename.slice(dot + 1).toLowerCase()] ?? null;
}

function mimeCategory(mimetype: string | null): FileTypeCategory | null {
  const mime = normalizedMimeType(mimetype);
  if (!mime) {
    return null;
  }
  if (mime === "application/pdf") return "pdf";
  if (mime === "text/csv" || mime.includes("spreadsheet") || mime.includes("ms-excel")) {
    return "spreadsheet";
  }
  if (mime.includes("presentation") || mime.includes("ms-powerpoint")) return "slides";
  if (
    mime.includes("wordprocessing") ||
    mime === "application/msword" ||
    mime === "application/rtf" ||
    mime === "application/vnd.oasis.opendocument.text"
  ) {
    return "document";
  }
  if (
    mime === "application/zip" ||
    mime === "application/gzip" ||
    mime === "application/x-tar" ||
    mime === "application/x-7z-compressed" ||
    mime === "application/vnd.rar" ||
    mime === "application/x-rar-compressed"
  ) {
    return "archive";
  }
  if (mime.startsWith("image/")) return "image";
  if (mime.startsWith("audio/")) return "audio";
  if (mime.startsWith("video/")) return "video";
  if (mime.startsWith("text/") || mime === "application/json") return "text";
  return null;
}

/**
 * Whether the MIME type names a NON-TEXT format (PDF, image, video, audio,
 * archive, spreadsheet, slides, word-processing document). Only this overrides a
 * Markdown filename (#2119): a `text/*` or JSON type, a generic type or an
 * unknown one leaves `.md`/`.markdown` a Markdown document.
 */
export function mimeTypeNamesNonTextFormat(mimetype: string | null): boolean {
  const category = mimeCategory(mimetype);
  return category !== null && category !== "text" && category !== "other";
}

/** Whether the MIME type itself says the attachment is a Markdown document. */
export function isMarkdownMimeType(mimetype: string | null): boolean {
  return MARKDOWN_MIME_TYPES.has(normalizedMimeType(mimetype));
}

/** Whether the filename's extension is one the document renderer draws (#2097). */
export function isMarkdownFilename(filename: string): boolean {
  return extensionFacts(filename)?.markdownDocument === true;
}

export function fileTypeCategory(
  filename: string,
  mimetype: string | null,
  kind: TimelineMediaKind
): FileTypeCategory {
  // The extension decides the tile; a generic, absent or unknown MIME type, and
  // a file with no usable extension, fall through to the other source.
  const category = extensionFacts(filename)?.category ?? mimeCategory(mimetype);
  return category ?? (kind === "Audio" ? "audio" : kind === "Video" ? "video" : "other");
}
