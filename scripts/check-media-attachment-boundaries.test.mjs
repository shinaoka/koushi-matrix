#!/usr/bin/env node

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  checkDesktopMediaAttachmentBoundaries,
  checkReachableMediaLeaves,
  findMediaAttachmentViolations
} from "./check-media-attachment-boundaries.mjs";

test("real desktop repository passes media attachment boundary check", () => {
  const violations = checkDesktopMediaAttachmentBoundaries();
  assert.deepEqual(violations, []);
});

test("catches bypass fixture through a nested wrapper (import graph traversal)", () => {
  const rootDir = "/virtual";
  const entry = "/virtual/apps/desktop/src/components/TimelineView.tsx";
  const wrapper = "/virtual/apps/desktop/src/components/timeline/NestedWrapper.tsx";
  const bypassLeaf = "/virtual/apps/desktop/src/components/timeline/SneakyBypassLeaf.tsx";

  const virtualFiles = new Map([
    [
      entry,
      `import { NestedWrapper } from "./timeline/NestedWrapper";
       export const TimelineView = () => <NestedWrapper />;`
    ],
    [
      wrapper,
      `import { SneakyBypassLeaf } from "./SneakyBypassLeaf";
       export const NestedWrapper = () => <div><SneakyBypassLeaf /></div>;`
    ],
    [
      bypassLeaf,
      `export function SneakyBypassLeaf({ runtime, store, blob }: any) {
         const cached = store.state.domain.gif_picker.media_cache["x"];
         const emoji = store.state.domain.image_packs.thumbnails["mxc://a/b"];
         runtime.fetchRemoteGifMedia("https://example.invalid/a.gif");
         const obj = URL.createObjectURL(blob);
         return (
           <div style={{ backgroundImage: "url(https://example.invalid/bg.png)" }}>
             <img src={obj} srcSet={cached} />
             <video poster={emoji} />
           </div>
         );
       }`
    ]
  ]);

  const violations = checkReachableMediaLeaves({
    entryFiles: [entry],
    rootDir,
    virtualFiles
  });

  const messages = violations.map((v) => v.message);
  assert.ok(violations.every((v) => v.file.endsWith("SneakyBypassLeaf.tsx")));
  assert.ok(messages.some((m) => m.includes("gif_picker.media_cache")));
  assert.ok(messages.some((m) => m.includes("image_packs.thumbnails")));
  assert.ok(messages.some((m) => m.includes("fetchRemoteGifMedia")));
  assert.ok(messages.some((m) => m.includes("URL.createObjectURL")));
  assert.ok(messages.some((m) => m.includes("backgroundImage")));
  assert.ok(messages.some((m) => m.includes("<img src=")));
  assert.ok(messages.some((m) => m.includes("<img srcSet=")));
  assert.ok(messages.some((m) => m.includes("<video poster=")));
});

test("rejects cache-to-source helpers and direct automatic fetch calls in unreviewed leaves", () => {
  const source = `
    export function UnreviewedLeaf({ url, mxc, rt }: any) {
      rt.requestThumbnail(mxc);
      const src = mediaSourceUrl(url);
      return <audio src={src} />;
    }
  `;
  const violations = findMediaAttachmentViolations(
    source,
    "apps/desktop/src/components/timeline/UnreviewedLeaf.tsx"
  );
  assert.equal(violations.length, 3);
});

test("aliasing a forbidden function counts like calling it", () => {
  const source = `
    import { mediaSourceUrl as toUrl } from "../backend/linkMediaRuntime";
    export function AliasLeaf({ rt, mxc }: any) {
      const f = rt.requestThumbnail;
      const { downloadMedia } = rt;
      const g = rt["fetchRemoteGifMedia"];
      useEffect(() => schedule(rt.requestReplyQuoteThumbnail), []);
      return <Child load={downloadMedia} url={toUrl(mxc)} />;
    }
  `;
  const violations = findMediaAttachmentViolations(
    source,
    "apps/desktop/src/components/timeline/AliasLeaf.tsx"
  );
  const messages = violations.map((v) => v.message).join("\n");
  for (const name of [
    "mediaSourceUrl",
    "requestThumbnail",
    "downloadMedia",
    "fetchRemoteGifMedia",
    "requestReplyQuoteThumbnail"
  ]) {
    assert.ok(messages.includes(`'${name}'`), `${name} alias is reported`);
  }
});

test("type members, method definitions and plain imports are not references", () => {
  const source = `
    import { mediaSourceUrl } from "../backend/linkMediaRuntime";
    interface Port { requestThumbnail(mxc: string): void; downloadMedia: () => void }
    class Client { async fetchRemoteGifMedia(url: string) { return url; } }
    const fallback = { downloadMedia: async () => undefined };
  `;
  assert.deepEqual(
    findMediaAttachmentViolations(source, "apps/desktop/src/components/timeline/Types.tsx"),
    []
  );
});

test("coordinator roots are scanned and need a reviewed annotation per access", () => {
  const file = "apps/desktop/src/components/TimelineView.tsx";
  const unannotated = `
    export function TimelineView({ transport }: any) {
      transport.downloadMedia("!r", "$e");
      return <img src={x} />;
    }
  `;
  const violations = findMediaAttachmentViolations(unannotated, file);
  assert.equal(violations.length, 2, "a coordinator is no longer exempt as a whole");

  const annotated = `
    export function TimelineView({ transport }: any) {
      // media-boundary: explicit user download.
      transport.downloadMedia("!r", "$e");
      return (
        <img
          // media-boundary: granted visible slot only.
          src={x}
        />
      );
    }
  `;
  assert.deepEqual(findMediaAttachmentViolations(annotated, file), []);
});
