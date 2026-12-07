import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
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

test("a comment hides a match, a URL string before it does not", () => {
  const html = rule("single-raw-html-sink");
  const scan = (source) => scanSource(html, "apps/desktop/src/a.ts", source).length;
  assert.equal(scan('const u = "https://example.org"; node.innerHTML = html;'), 1);
  assert.equal(scan("const u = `file://${dir}`; node.innerHTML = html;"), 1);
  assert.equal(scan("// node.innerHTML = html;"), 0);
  assert.equal(scan("/* node.innerHTML =\n   html; */ const ok = 1;"), 0);
  const env = rule("no-compile-time-manifest-dir");
  const rust = "fn f<'a>(s: &'a str) {}\nlet u = \"http://x\"; let p = env!(\"CARGO_MANIFEST_DIR\");";
  assert.deepEqual(scanSource(env, "crates/x/src/a.rs", rust).map((hit) => hit.split(": ")[0]), ["crates/x/src/a.rs:2"]);
  // A quote inside a char literal must not open a string: if it did, the
  // comment after it would stay unblanked and be reported.
  for (const chars of ["'\"'", "'\\\"'", "'\\''", "'é'"]) {
    const commented = `let q = ${chars}; // env!("CARGO_MANIFEST_DIR")`;
    assert.equal(scanSource(env, "crates/x/src/a.rs", commented).length, 0, chars);
    const live = `let q = ${chars}; let p = env!("CARGO_MANIFEST_DIR");`;
    assert.equal(scanSource(env, "crates/x/src/a.rs", live).length, 1, chars);
  }
});

test("a file not yet added to git is checked, and build output is skipped", () => {
  const root = mkdtempSync(join(tmpdir(), "agent-rules-tree-"));
  const put = (path, text) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  try {
    for (const copy of [".claude", ".agents", ".opencode"]) put(`${copy}/skills/koushi-release/SKILL.md`, "same\n");
    put("apps/desktop/src/fresh.ts", "node.innerHTML = html;\n");
    put("crates/x/target/debug/build/out.rs", 'env!("CARGO_MANIFEST_DIR")\n');
    put("apps/desktop/node_modules/pkg/index.ts", "node.innerHTML = html;\n");
    assert.deepEqual(run(root).map((failure) => failure.split(": ")[0]), ["apps/desktop/src/fresh.ts:1"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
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
