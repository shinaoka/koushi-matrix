#!/usr/bin/env node

/**
 * #2605 Stage B: AST & import-graph boundary guard for timeline and gallery
 * media leaves.
 *
 * Traces every production module reachable from the timeline and gallery roots
 * (`TimelineView.tsx`, `mediaLists.tsx`) and verifies that:
 * - direct automatic fetch calls (`fetchRemoteGifMedia`, `requestThumbnail`,
 *   `downloadMedia`, `requestReplyQuoteThumbnail`),
 * - cache-to-source URL helpers (`mediaSourceUrl`, `mediaStillSourceUrl`,
 *   `renderableThumbnailSourceUrl`, `renderableThumbnailStillSourceUrl`),
 * - direct global picker cache reads (`gif_picker.media_cache`,
 *   `image_packs.thumbnails`),
 * - unguarded DOM media attributes (`<img src|srcSet>`, `<source src|srcSet>`,
 *   `<video src|poster>`, `<audio src>`),
 * - inline CSS `url(...)` styles, and
 * - `URL.createObjectURL`
 * are confined strictly to reviewed display-demand attachment adapters or
 * documented explicit-consumer exceptions. A reference that aliases one of
 * those functions (`const f = rt.requestThumbnail`, destructuring, imports)
 * counts like a call. The coordinator roots are scanned too: each access in
 * them needs a reviewed `media-boundary:` annotation.
 */

import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import ts from "../apps/desktop/node_modules/typescript/lib/typescript.js";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/**
 * Reviewed attachment adapters and documented explicit-consumer exceptions.
 * Every entry names its owner and the automated test proving release/cleanup.
 */
export const APPROVED_MEDIA_ADAPTERS = new Map([
  [
    "apps/desktop/src/components/timeline/TimelineMedia.tsx",
    "Display-demand inline/sticker/file slot attachment adapter (TimelineView.media.test.tsx, timeline-resource-lifetime.spec.ts)"
  ],
  [
    "apps/desktop/src/components/timeline/TimelineRemoteGifCard.tsx",
    "Display-demand provider-GIF slot attachment adapter (mediaOwnershipReproduction2605.test.tsx)"
  ],
  [
    "apps/desktop/src/components/timeline/ReplyQuoteThumbnail.tsx",
    "Display-demand quote thumbnail slot attachment adapter (TimelineView.quoteDemand2545.test.tsx)"
  ],
  [
    "apps/desktop/src/components/timeline/TimelineItemRow.tsx",
    "Row slot adapter for avatar/receipt/link-preview displayMedia and passive GIF/emoji delegation (mediaOwnershipReproduction2605.test.tsx)"
  ],
  [
    "apps/desktop/src/components/timeline/ReceiptReaders.tsx",
    "Explicit receipt-popover avatar blob owner, revoked on popover close (ReceiptReaders.test.tsx)"
  ],
  [
    "apps/desktop/src/components/timeline/InlineMediaPlayer.tsx",
    "Explicit inline audio/video player with owned object URL revoked on close (InlineMediaPlayer.test.tsx)"
  ],
  [
    "apps/desktop/src/components/timeline/pdfThumbnailQueue.ts",
    "Display-demand bounded PDF thumbnail object-URL adapter, revoked once on visible exit (pdfThumbnailQueue.test.ts)"
  ],
  [
    "apps/desktop/src/components/CustomEmojiImage.tsx",
    "Passive display-demand emoji leaf + explicit picker/composer/settings consumer (CustomEmojiImage.test.tsx, mediaOwnershipReproduction2605.test.tsx)"
  ],
  [
    "apps/desktop/src/components/AnimatedGifImage.tsx",
    "Detached/reduced-motion GIF playback primitive (AnimatedGifImage.test.tsx, gif-picker-playback.spec.ts)"
  ],
  [
    "apps/desktop/src/components/Shell.tsx",
    "Explicit shell/header avatar primitive (EntityAvatar) outside timeline row leaves"
  ],
  [
    "apps/desktop/src/components/EmojiPicker.tsx",
    "Explicit popover emoji picker consumer, released on popover close (emoji-picker.spec.ts)"
  ],
  [
    "apps/desktop/src/components/StickerPicker.tsx",
    "Explicit popover sticker picker consumer, released on popover close (StickerPicker.test.tsx)"
  ],
  [
    "apps/desktop/src/components/GifPicker.tsx",
    "Explicit popover GIF picker consumer, released on popover close (GifPicker.test.tsx)"
  ],
  [
    "apps/desktop/src/components/composer.tsx",
    "Explicit composer draft/quote/upload preview consumer, released on send/cancel/dismiss (composer.gifUpload.test.tsx)"
  ],
  [
    "apps/desktop/src/components/dialogs.tsx",
    "Explicit modal upload/settings preview dialog, revoked on dialog close"
  ],
  [
    "apps/desktop/src/components/timeline/useTimelineRowTransportActions.ts",
    "Explicit user-initiated row download action callback forwarded from TimelineView (TimelineView.media.test.tsx)"
  ],
  [
    "apps/desktop/src/domain/objectUrlDiagnostics.ts",
    "Shared tracked object URL wrapper (`createTrackedObjectURL` / `revokeTrackedObjectURL`) used by approved adapters (objectUrlDiagnostics.test.ts)"
  ],
  [
    "apps/desktop/src/backend/linkMediaRuntime.ts",
    "Backend media URL adapter"
  ],
  [
    "apps/desktop/src/backend/tauri/linkMediaPort.ts",
    "Tauri link/media port adapter"
  ],
  [
    "apps/desktop/src/backend/browser/linkMediaPort.ts",
    "Browser QA link/media port adapter"
  ]
]);

/**
 * Coordinator modules: their own contents ARE scanned. Each media access in
 * them must carry a reviewed `media-boundary:` comment (same line or the
 * comment lines directly above it) naming why it is an attachment adapter or
 * explicit consumer; any unannotated access is a violation (#2605 review).
 */
export const ANNOTATED_MEDIA_COORDINATORS = new Map([
  [
    "apps/desktop/src/components/TimelineView.tsx",
    "Pane display-demand coordinator + explicit viewer handle lifecycle (TimelineView.media.test.tsx, timeline-demand-bounds.spec.ts)"
  ],
  [
    "apps/desktop/src/components/mediaLists.tsx",
    "Gallery-surface display-demand view owner (RoomMediaGallery) for visible tiles only (mediaOwnershipReproduction2605.test.tsx, mediaLists.test.tsx)"
  ],
  [
    "apps/desktop/src/components/mediaViewer.tsx",
    "Explicit full-screen media viewer with selection-scoped hold and zero neighbour prefetch (mediaViewer.test.tsx, mediaOwnershipReproduction2605.test.tsx)"
  ],
]);

export const MEDIA_BOUNDARY_ANNOTATION = "media-boundary:";

const FORBIDDEN_CALL_NAMES = new Set([
  "fetchRemoteGifMedia",
  "requestThumbnail",
  "downloadMedia",
  "requestReplyQuoteThumbnail",
  "mediaSourceUrl",
  "mediaStillSourceUrl",
  "renderableThumbnailSourceUrl",
  "renderableThumbnailStillSourceUrl"
]);

const MEDIA_JSX_ATTRS = new Map([
  ["img", new Set(["src", "srcSet"])],
  ["source", new Set(["src", "srcSet"])],
  ["video", new Set(["src", "poster"])],
  ["audio", new Set(["src"])]
]);

/** A member or function name being defined (a type member, a method, an
 * object-literal key or a function declaration), not a value reference. */
function isDefinitionName(node) {
  const parent = node.parent;
  return (
    (ts.isPropertySignature(parent) ||
      ts.isMethodSignature(parent) ||
      ts.isMethodDeclaration(parent) ||
      ts.isPropertyDeclaration(parent) ||
      ts.isPropertyAssignment(parent) ||
      ts.isFunctionDeclaration(parent)) &&
    parent.name === node
  );
}

/** `import { mediaSourceUrl }` keeps the name, so every call stays visible to
 * the call check; a renaming import (`as f`) is an alias and is reported. */
function isPlainImport(node) {
  const parent = node.parent;
  return ts.isImportSpecifier(parent) && parent.propertyName === undefined;
}

function scriptKindFor(fileName) {
  return fileName.endsWith(".tsx") || fileName.endsWith(".jsx")
    ? ts.ScriptKind.TSX
    : ts.ScriptKind.TS;
}

/**
 * Scan one source file for forbidden direct media fetches, cache-to-source
 * helpers, store cache reads, unguarded DOM media attributes, inline CSS
 * `url(...)`, or `URL.createObjectURL`.
 */
export function findMediaAttachmentViolations(
  sourceText,
  fileName,
  approved = APPROVED_MEDIA_ADAPTERS,
  coordinators = ANNOTATED_MEDIA_COORDINATORS
) {
  const normalized = fileName.replaceAll("\\", "/");
  if (approved.has(normalized)) {
    return [];
  }
  const requireAnnotation = coordinators.has(normalized);

  const sourceFile = ts.createSourceFile(
    normalized,
    sourceText,
    ts.ScriptTarget.Latest,
    true,
    scriptKindFor(normalized)
  );
  const violations = [];
  const reported = new Set();
  const lines = sourceText.split(/\r?\n/);

  // A coordinator access is approved by a `media-boundary:` comment on its
  // own line or on the contiguous comment lines directly above it.
  function annotated(line) {
    if (lines[line]?.includes(MEDIA_BOUNDARY_ANNOTATION)) return true;
    for (let index = line - 1; index >= 0; index -= 1) {
      const text = lines[index].trim();
      if (!(text.startsWith("//") || text.startsWith("*") || text.startsWith("/*") || text.startsWith("{/*"))) {
        return false;
      }
      if (text.includes(MEDIA_BOUNDARY_ANNOTATION)) return true;
    }
    return false;
  }

  function add(node, message) {
    const start = node.getStart(sourceFile);
    if (reported.has(start)) return;
    reported.add(start);
    const location = sourceFile.getLineAndCharacterOfPosition(start);
    if (requireAnnotation && annotated(location.line)) return;
    violations.push({
      file: normalized,
      line: location.line + 1,
      column: location.character + 1,
      message
    });
  }

  function visit(node) {
    // 0. References that alias a forbidden function past the call check:
    //    `const f = rt.requestThumbnail`, `rt["downloadMedia"]`,
    //    `const { requestThumbnail } = rt`, `import { mediaSourceUrl }`,
    //    or passing it on as a value. Type member names are not references.
    if (
      ts.isPropertyAccessExpression(node) &&
      FORBIDDEN_CALL_NAMES.has(node.name.text) &&
      !(ts.isCallExpression(node.parent) && node.parent.expression === node)
    ) {
      add(node, `reference to '${node.name.text}' is confined to reviewed media attachment adapters`);
    }
    if (
      ts.isElementAccessExpression(node) &&
      ts.isStringLiteralLike(node.argumentExpression) &&
      FORBIDDEN_CALL_NAMES.has(node.argumentExpression.text)
    ) {
      add(
        node,
        `reference to '${node.argumentExpression.text}' is confined to reviewed media attachment adapters`
      );
    }
    if (
      ts.isIdentifier(node) &&
      FORBIDDEN_CALL_NAMES.has(node.text) &&
      !(ts.isPropertyAccessExpression(node.parent) && node.parent.name === node) &&
      !(ts.isCallExpression(node.parent) && node.parent.expression === node) &&
      !isDefinitionName(node) &&
      !isPlainImport(node)
    ) {
      add(node, `reference to '${node.text}' is confined to reviewed media attachment adapters`);
    }

    // 1. Forbidden call expressions (direct fetch, cache-to-source helpers, URL.createObjectURL)
    if (ts.isCallExpression(node)) {
      const expr = node.expression;
      if (ts.isIdentifier(expr) && FORBIDDEN_CALL_NAMES.has(expr.text)) {
        add(node, `direct call to '${expr.text}' is confined to reviewed media attachment adapters`);
      } else if (ts.isPropertyAccessExpression(expr)) {
        const name = expr.name.text;
        if (FORBIDDEN_CALL_NAMES.has(name)) {
          add(node, `direct call to '${name}' is confined to reviewed media attachment adapters`);
        }
        if (name === "createObjectURL") {
          add(node, "URL.createObjectURL is confined to reviewed media attachment adapters");
        }
      }
    }

    // 2. Direct global picker cache reads (gif_picker.media_cache / image_packs.thumbnails)
    if (ts.isPropertyAccessExpression(node)) {
      const prop = node.name.text;
      if (prop === "media_cache" && node.expression.getText(sourceFile).includes("gif_picker")) {
        add(node, "direct read of gif_picker.media_cache is forbidden in media leaves");
      }
      if (prop === "thumbnails" && node.expression.getText(sourceFile).includes("image_packs")) {
        add(node, "direct read of image_packs.thumbnails is forbidden in media leaves");
      }
    }

    // 3. Unguarded DOM media attributes (<img src/srcSet>, <video src/poster>, <audio src>, <source src/srcSet>)
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const tag = ts.isIdentifier(node.tagName) ? node.tagName.text : null;
      const forbiddenAttrs = tag ? MEDIA_JSX_ATTRS.get(tag) : null;
      if (forbiddenAttrs) {
        for (const prop of node.attributes.properties) {
          if (ts.isJsxAttribute(prop) && forbiddenAttrs.has(prop.name.text)) {
            add(
              prop,
              `unguarded <${tag} ${prop.name.text}=...> is confined to reviewed media attachment adapters`
            );
          }
        }
      }
    }

    // 4. CSS url(...) inside style object string literals or template expressions
    if (ts.isPropertyAssignment(node)) {
      const propName = ts.isIdentifier(node.name)
        ? node.name.text
        : ts.isStringLiteral(node.name)
          ? node.name.text
          : null;
      if (
        propName &&
        /^(?:background|backgroundImage|maskImage|webkitMaskImage|listStyleImage|content)$/i.test(
          propName
        ) &&
        /\burl\s*\(/i.test(node.initializer.getText(sourceFile))
      ) {
        add(node, `inline CSS url(...) in '${propName}' is confined to reviewed media adapters`);
      }
    }

    ts.forEachChild(node, visit);
  }

  visit(sourceFile);
  return violations;
}

function resolveImportTarget(fromFile, specifier, fsRead = null) {
  if (!specifier.startsWith(".")) return null;
  const base = resolve(dirname(fromFile), specifier);
  const candidates = [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    join(base, "index.ts"),
    join(base, "index.tsx")
  ];
  for (const candidate of candidates) {
    if (fsRead) {
      if (fsRead.has(candidate)) return candidate;
    } else if (existsSync(candidate) && statSync(candidate).isFile()) {
      return candidate;
    }
  }
  return null;
}

function extractRelativeImports(sourceText, fileName) {
  const sourceFile = ts.createSourceFile(
    fileName,
    sourceText,
    ts.ScriptTarget.Latest,
    true,
    scriptKindFor(fileName)
  );
  const specifiers = [];
  function visit(node) {
    if (
      (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) &&
      node.moduleSpecifier &&
      ts.isStringLiteral(node.moduleSpecifier)
    ) {
      specifiers.push(node.moduleSpecifier.text);
    }
    ts.forEachChild(node, visit);
  }
  visit(sourceFile);
  return specifiers;
}

/**
 * Walk the import graph starting from `entryFiles` (absolute paths or keys in
 * `virtualFiles`) and collect all media-attachment boundary violations across
 * every reachable module, including through arbitrary nested wrappers.
 */
export function checkReachableMediaLeaves({
  entryFiles,
  rootDir = repoRoot,
  virtualFiles = null,
  approved = APPROVED_MEDIA_ADAPTERS
}) {
  const visited = new Set();
  const queue = [...entryFiles];
  const violations = [];

  while (queue.length > 0) {
    const filePath = queue.shift();
    if (visited.has(filePath)) continue;
    visited.add(filePath);

    const text = virtualFiles ? virtualFiles.get(filePath) : readFileSync(filePath, "utf8");
    if (typeof text !== "string") continue;

    const rel = relative(rootDir, filePath).replaceAll("\\", "/");
    if (rel.includes(".test.") || rel.includes(".spec.") || rel.includes("testSupport")) {
      continue;
    }

    violations.push(...findMediaAttachmentViolations(text, rel, approved));

    for (const specifier of extractRelativeImports(text, rel)) {
      const target = resolveImportTarget(filePath, specifier, virtualFiles);
      if (target && !visited.has(target)) {
        queue.push(target);
      }
    }
  }

  return violations;
}

export function checkDesktopMediaAttachmentBoundaries() {
  return checkReachableMediaLeaves({
    entryFiles: [
      join(repoRoot, "apps", "desktop", "src", "components", "TimelineView.tsx"),
      join(repoRoot, "apps", "desktop", "src", "components", "mediaLists.tsx")
    ]
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const violations = checkDesktopMediaAttachmentBoundaries();
  if (violations.length === 0) {
    console.log(
      "check-media-attachment-boundaries: ok — all reachable timeline and gallery media leaves respect attachment boundaries."
    );
  } else {
    console.error(
      "check-media-attachment-boundaries: FAILED — unguarded media fetches/sources found outside reviewed attachment adapters:"
    );
    for (const violation of violations) {
      console.error(
        `  ${violation.file}:${violation.line}:${violation.column}: ${violation.message}`
      );
    }
    process.exitCode = 1;
  }
}
