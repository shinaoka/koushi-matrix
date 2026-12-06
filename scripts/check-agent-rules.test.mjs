import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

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

test("matches that span lines or use a variant spelling are still caught", () => {
  const env = rule("no-compile-time-manifest-dir");
  const split = 'let p = PathBuf::from(\n    env!(\n        "CARGO_MANIFEST_DIR"\n    ),\n);';
  assert.deepEqual(
    scanSource(env, "crates/x/tests/a.rs", split).map((hit) => hit.split(": ")[0]),
    ["crates/x/tests/a.rs:2"]
  );
  assert.equal(scanSource(env, "crates/x/src/a.rs", 'option_env!("CARGO_MANIFEST_DIR")').length, 1);
  const html = rule("single-raw-html-sink");
  assert.equal(scanSource(html, "apps/desktop/src/a.ts", "node.innerHTML += html;").length, 1);
});

test("the CLI still runs when invoked through a symlink in a path with spaces", () => {
  const dir = mkdtempSync(join(tmpdir(), "agent rules "));
  try {
    const link = join(dir, "check agent rules.mjs");
    symlinkSync(fileURLToPath(new URL("./check-agent-rules.mjs", import.meta.url)), link);
    const out = execFileSync(process.execPath, [link], { encoding: "utf8" });
    assert.match(out, /agent rules ok/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
