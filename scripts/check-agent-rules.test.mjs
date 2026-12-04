import assert from "node:assert/strict";
import { test } from "node:test";

import { RULES, run, scanSource } from "./check-agent-rules.mjs";

const rule = (id) => RULES.find((candidate) => candidate.id === id);

test("the tree passes every agent rule", () => {
  assert.deepEqual(run(), []);
});

test("compile-time CARGO_MANIFEST_DIR is rejected, the run-time read is not", () => {
  const r = rule("no-compile-time-manifest-dir");
  assert.equal(scanSource(r, "crates/x/tests/a.rs", 'let p = env!("CARGO_MANIFEST_DIR");').length, 1);
  assert.equal(scanSource(r, "crates/x/tests/a.rs", 'std::env::var_os("CARGO_MANIFEST_DIR")').length, 0);
  assert.equal(scanSource(r, "crates/x/src/a.rs", '// env!("CARGO_MANIFEST_DIR") is banned').length, 0);
});

test("a second raw HTML sink is rejected; the owned sink and tests are not", () => {
  const r = rule("single-raw-html-sink");
  assert.equal(scanSource(r, "apps/desktop/src/A.tsx", "<div dangerouslySetInnerHTML={x} />").length, 1);
  assert.equal(scanSource(r, "apps/desktop/src/a.ts", "node.innerHTML = html;").length, 1);
  assert.equal(scanSource(r, "apps/desktop/src/a.ts", "if (node.innerHTML === html) {}").length, 0);
  assert.equal(scanSource(r, "apps/desktop/src/a.ts", 'el.insertAdjacentHTML("beforeend", h)').length, 1);
  assert.equal(
    scanSource(r, "apps/desktop/src/components/timeline/TimelineMessageBody.tsx", "dangerouslySetInnerHTML").length,
    0
  );
  assert.equal(scanSource(r, "apps/desktop/src/A.test.tsx", "el.innerHTML = x").length, 0);
});

test("a direct send-queue send is rejected", () => {
  const r = rule("send-through-timeline");
  assert.equal(scanSource(r, "crates/koushi-core/src/a.rs", "room.send_queue().send(content).await").length, 1);
  assert.equal(scanSource(r, "crates/koushi-core/src/a.rs", "room.send_queue().set_enabled(true)").length, 0);
});
