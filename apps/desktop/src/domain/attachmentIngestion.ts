import type { ComposerTarget, StageUploadBytesRequestItem } from "./types";

type AttachmentTransfer = {
  files: ArrayLike<File>;
  items: ArrayLike<{ kind: string }>;
  types: ArrayLike<string>;
};

export function attachmentTransferHasFiles(transfer: AttachmentTransfer): boolean {
  return (
    Array.from(transfer.types).includes("Files") ||
    Array.from(transfer.items).some((item) => item.kind === "file") ||
    transfer.files.length > 0
  );
}

export function filesFromAttachmentTransfer(transfer: AttachmentTransfer): File[] {
  return attachmentTransferHasFiles(transfer) ? Array.from(transfer.files) : [];
}

/**
 * WebKitGTK hides clipboard images from the paste event, so a paste that offers
 * neither files nor plain text is the only case worth a native clipboard read.
 */
export function attachmentPasteNeedsNativeImageRead(
  transfer: AttachmentTransfer & { getData(format: string): string }
): boolean {
  return !attachmentTransferHasFiles(transfer) && transfer.getData("text/plain") === "";
}

export async function ingestAttachmentFiles(
  files: Iterable<File>,
  ingest: (files: File[]) => void | Promise<void>
): Promise<boolean> {
  const orderedFiles = Array.from(files);
  if (orderedFiles.length === 0) {
    return false;
  }
  await ingest(orderedFiles);
  return true;
}

/**
 * #2387: Linux WebKitGTK reports `.wav` files via shared-mime-info as
 * `audio/vnd.wave`, and other platforms may report `audio/wave`,
 * `audio/x-pn-wav`, or `audio/x-wav`. Canonicalize WAV aliases to `audio/wav`
 * at composer staging (matching the MCP upload path) without renaming other
 * MIME types.
 */
const WAV_MIME_ALIASES: ReadonlySet<string> = new Set([
  "audio/vnd.wave",
  "audio/wave",
  "audio/x-pn-wav",
  "audio/x-wav"
]);

function normalizeStagedMimeType(mimeType: string): string {
  if (!mimeType) {
    return "application/octet-stream";
  }
  const essence = mimeType.split(";")[0]?.trim().toLowerCase() ?? "";
  if (WAV_MIME_ALIASES.has(essence)) {
    return "audio/wav";
  }
  return mimeType;
}

export async function stageAttachmentFiles(
  target: ComposerTarget,
  files: Iterable<File>,
  startPosition: number,
  createStagedId: (position: number) => string,
  stage: (target: ComposerTarget, items: StageUploadBytesRequestItem[]) => Promise<unknown>
): Promise<boolean> {
  const orderedFiles = Array.from(files);
  if (orderedFiles.length === 0) {
    return false;
  }
  const items = await Promise.all(
    orderedFiles.map(async (file, index) => {
      const position = startPosition + index + 1;
      return {
        stagedId: createStagedId(position),
        position,
        filename: file.name || "attachment",
        mimeType: normalizeStagedMimeType(file.type),
        bytes: Array.from(new Uint8Array(await file.arrayBuffer()))
      };
    })
  );
  await stage(target, items);
  return true;
}
