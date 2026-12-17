#!/usr/bin/env node
// Agent-facing rules that used to be prose in AGENTS.md / docs/agents and are
// now checked instead. Each rule carries its own rationale in the failure
// message, so the prose it replaced can go.
//
// Files are found by walking the working tree, so a new file is checked before
// `git add`. Patterns run over the whole file with comments blanked (string
// literals are kept, so a `//` inside "https://..." does not hide the rest of
// the line), and a call split across lines is still caught.
//
// Run standalone: node scripts/check-agent-rules.mjs
// Wired into: npm --prefix apps/desktop run lint

import { existsSync, readFileSync, readdirSync, realpathSync } from "node:fs";
import { dirname, extname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

export const RULES = [
  {
    id: "no-compile-time-manifest-dir",
    roots: ["crates", "apps", "tests"],
    extensions: [".rs"],
    pattern: /\b(?:option_)?env!\(\s*"CARGO_MANIFEST_DIR"\s*\)/g,
    allow: [],
    why:
      'env!("CARGO_MANIFEST_DIR") records the absolute checkout path in dep-info, so kache ' +
      "rebuilds the crate in every checkout. Use include_bytes!/include_str! with a path " +
      'relative to the source file, or std::env::var_os("CARGO_MANIFEST_DIR") at run time.'
  },
  {
    id: "single-raw-html-sink",
    roots: ["apps/desktop/src"],
    extensions: [".ts", ".tsx"],
    pattern: /dangerouslySetInnerHTML|\.(?:inner|outer)HTML\s*\+?=(?!=)|insertAdjacentHTML\s*\(/g,
    allow: ["apps/desktop/src/components/timeline/TimelineMessageBody.tsx"],
    skipTests: true,
    why:
      "Core sanitizes Matrix HTML into TimelineItem.formatted; React renders only that " +
      "Rust-owned DTO, through the one sink in TimelineMessageBody.tsx. Render through it " +
      "instead of adding another raw HTML sink."
  }
];

// The same skill is shipped to several agent harnesses; the copies must not drift.
export const MIRRORED_FILES = [
  [
    ".claude/skills/koushi-release/SKILL.md",
    ".agents/skills/koushi-release/SKILL.md",
    ".opencode/skills/koushi-release/SKILL.md"
  ]
];

// Build output, dependencies and the vendored SDK are not ours to check.
const SKIPPED_DIRS = new Set(["node_modules", "dist", "build", "vendor", ".git"]);
const isSkippedDir = (name) => SKIPPED_DIRS.has(name) || name.startsWith("target");

// Blank `//` and `/* */` comments, keeping string literals and every newline so
// match offsets still map to the original lines. Rust gets only `"` strings,
// because a `'` there may open a lifetime; a char literal such as `'"'` or
// `'\''` is copied whole so its quote cannot open a string.
export function blankComments(source, path) {
  const quotes = path.endsWith(".rs") ? ['"'] : ['"', "'", "`"];
  let out = "";
  let quote = null;
  for (let i = 0; i < source.length; i += 1) {
    const ch = source[i];
    if (quote) {
      out += ch;
      if (ch === "\\" && i + 1 < source.length) out += source[++i];
      else if (ch === quote) quote = null;
    } else if (ch === "'" && path.endsWith(".rs") && rustCharLength(source, i) > 0) {
      const length = rustCharLength(source, i);
      out += source.slice(i, i + length);
      i += length - 1;
    } else if (quotes.includes(ch)) {
      quote = ch;
      out += ch;
    } else if (ch === "/" && source[i + 1] === "/") {
      while (i < source.length && source[i] !== "\n") {
        out += " ";
        i += 1;
      }
      if (i < source.length) out += "\n";
    } else if (ch === "/" && source[i + 1] === "*") {
      const end = source.indexOf("*/", i + 2);
      const stop = end === -1 ? source.length : end + 2;
      out += source.slice(i, stop).replace(/[^\n]/g, " ");
      i = stop - 1;
    } else {
      out += ch;
    }
  }
  return out;
}

// Length of a Rust char literal starting at `start` ('x', '\n', '\'', '\u{1F600}'),
// or 0 when the quote opens a lifetime instead.
function rustCharLength(source, start) {
  if (source[start + 1] === "\\") {
    const end = source.indexOf("'", start + 3);
    return end === -1 || source.slice(start, end).includes("\n") ? 0 : end - start + 1;
  }
  const [char] = String.fromCodePoint(source.codePointAt(start + 1) ?? 0x0a);
  return char !== "\n" && source[start + 1 + char.length] === "'" ? char.length + 2 : 0;
}

export function scanSource(rule, path, source) {
  if (rule.allow.includes(path)) return [];
  if (rule.skipTests && /\.test\.tsx?$/.test(path)) return [];
  const code = blankComments(source, path);
  const lines = new Set();
  for (const match of code.matchAll(rule.pattern)) {
    lines.add(code.slice(0, match.index).split("\n").length);
  }
  return [...lines].map((line) => `${path}:${line}: [${rule.id}] ${rule.why}`);
}

function sourceFiles(root, directory, extensions) {
  if (!existsSync(directory)) return [];
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return isSkippedDir(entry.name) ? [] : sourceFiles(root, path, extensions);
    if (!entry.isFile() || !extensions.includes(extname(entry.name))) return [];
    return [relative(root, path).split(sep).join("/")];
  });
}

export function run(root = repoRoot) {
  const failures = [];
  for (const rule of RULES) {
    for (const top of rule.roots) {
      for (const path of sourceFiles(root, join(root, top), rule.extensions)) {
        failures.push(...scanSource(rule, path, readFileSync(join(root, path), "utf8")));
      }
    }
  }
  for (const group of MIRRORED_FILES) {
    const present = group.filter((path) => existsSync(join(root, path)));
    for (const path of group.filter((candidate) => !present.includes(candidate))) {
      failures.push(`${path}: [mirrored-skill] missing; copy ${present[0] ?? group[0]} to it`);
    }
    const [first, ...rest] = present.map((path) => [path, readFileSync(join(root, path))]);
    for (const [path, bytes] of rest) {
      if (!bytes.equals(first[1])) {
        failures.push(`${path}: [mirrored-skill] differs from ${first[0]}; copy one over the other`);
      }
    }
  }
  return failures;
}

// Compare real paths: a symlinked path, one with spaces, or a Windows path
// must still run the check rather than skip it and exit 0.
const invokedDirectly =
  process.argv[1] !== undefined &&
  realpathSync(fileURLToPath(import.meta.url)) === realpathSync(process.argv[1]);

if (invokedDirectly) {
  const failures = run();
  if (failures.length > 0) {
    console.error(failures.join("\n"));
    process.exit(1);
  }
  console.log("agent rules ok");
}
