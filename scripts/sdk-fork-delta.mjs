#!/usr/bin/env node

// Reproduces the Matrix Rust SDK fork-delta inventory (#2903).
//
// The fork merges upstream, so its history and upstream's can have more than
// one merge base. `git merge-base` then prints only one of them, and a diff
// against that single base also counts upstream commits that the fork took in
// through the other base. This script reports both views: the single base, and
// the recursive merge of all bases (the tree `git merge` itself would use),
// which leaves only what the fork changed.
//
// Usage (the SDK checkout needs the revisions fetched):
//   git -C vendor/matrix-rust-sdk fetch \
//     https://github.com/matrix-org/matrix-rust-sdk.git main
//   node scripts/sdk-fork-delta.mjs --upstream SHA [--pin SHA] [--candidate SHA]
//     [--repo DIR] [--public-api DIR] [--paths]
//
// `--pin` defaults to the SDK checkout's HEAD; `--candidate` is a fork revision
// to compare it with. `--public-api DIR` also compares `cargo public-api`
// listings (needs that subcommand and a nightly toolchain), with the features
// this workspace enables. Listings are kept in DIR and reused.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Behaviour groups of the fork delta; the first match wins. The dispositions
 * are in docs/upstream/evidence/2903-sdk-fork-delta.md. A path outside every
 * group fails the run, so a new fork file needs a group.
 */
const GROUPS = [
  ["Fork CI, lock file and changelog", /^(\.github\/|Cargo\.lock$)|\/changelog\.d\//],
  [
    "Call sites adapted to fork API",
    /^(benchmarks|bindings|examples|labs|testing)\/|\/store\/migration_helpers\.rs$|matrix-sdk\/Cargo\.toml$|\/authentication\/oauth\//,
  ],
  ["Search configuration and index", /^crates\/matrix-sdk-search\/|\/search_index\/|\/message_search\.rs$/],
  [
    "Unread counts and receipts",
    /\/read_receipts(\/|\.rs$)|\/unread_index_tests\.rs$|\/unthreaded_(receipts|pagination)\.rs$|read_receipt_snapshot\.rs$/,
  ],
  [
    "Live tail",
    /\/caches\/room\/live_tail\.rs$/,
  ],
  [
    "Gap inspection and repair",
    /\/caches\/room\/pagination\.rs$|ui\/src\/timeline\/(tasks|mod|controller\/mod|event_item\/mod|event_item\/remote)\.rs$/,
  ],
  [
    "Room-list subscriptions and sync readiness",
    /\/room_list_service(\/|\.rs$)|\/sliding_sync(\/|\.rs$)|\/(encryption_)?sync_service\.rs$|\/response_processors\/room\//,
  ],
  [
    "Crypto",
    /^crates\/matrix-sdk-crypto\/|\/encryption(\/|\.rs$)|\/crypto_store|\/response_processors\/verification\.rs$|deserialized_responses\.rs$|processed_to_device_event|\/redecryptor\.rs$|\/(shared_room_history|identity_status_changes)|shared_room_history_window_tests/,
  ],
  ["Diagnostics", /\/focused_diagnostics\.rs$|matrix-sdk-base\/src\/(client|room\/(members|mod|room_info))\.rs$/],
  ["Event cache", /\/event_cache(\/|\.rs$|_store)|\/linked_chunk\/|matrix-sdk-sqlite\/|history_trim\.rs$|\/pinned_events\.rs$/],
  ["Timeline and threads", /^crates\/matrix-sdk-ui\//],
  ["Client, room and send queue", /^crates\/matrix-sdk(-base)?\//],
];

const API_CRATES = ["common", "base", "crypto", "sqlite", "search", "", "ui"].map((name) =>
  ["matrix-sdk", name].filter(Boolean).join("-")
);

const options = parseArguments(process.argv.slice(2));

try {
  main();
} catch (error) {
  console.error(`sdk-fork-delta: ${error.message}`);
  process.exit(1);
}

function main() {
  const upstream = commit(options.upstream);
  const pins = [["current pin", commit(options.pin)]];
  if (options.candidate) {
    pins.push(["candidate", commit(options.candidate)]);
  }
  console.log(`- upstream: \`${upstream}\``);
  for (const [name, pin] of pins) {
    console.log(`- ${name}: \`${pin}\``);
  }

  const views = pins.map(([name, pin]) => ({ name, pin, ...bases(pin, upstream) }));
  for (const view of views) {
    console.log(`- ${view.name}: merge base \`${view.single}\`; all merge bases ${view.all.map(code).join(", ")}; recursive base tree \`${view.tree}\``);
  }

  console.log("\n### Paths and lines\n");
  table(
    ["Base", "Pin", "Paths", "Lines", "Same as upstream", "Fork only", "Changed by both"],
    [
      ["Single", (view) => view.single],
      ["Recursive", (view) => view.tree],
    ].flatMap(([base, baseOf]) =>
      views.map((view) => {
        const delta = measure(baseOf(view), view.pin, upstream);
        const count = (kind) => number(delta.filter((file) => file.kind === kind).length);
        return [base, view.name, number(delta.length), total(delta), ...["same", "fork", "both"].map(count)];
      })
    )
  );

  const measured = views.map((view) => ({ ...view, files: measure(view.tree, view.pin, upstream) }));
  console.log("\n### Shipped and test lines, recursive base\n");
  table(
    ["Pin", "Shipped", "Inline tests", "Test files", "Other (CI, lock, docs, examples)"],
    measured.map(({ name, files }) => [
      name,
      ...["shipped", "inline", "test", "other"].map((kind) => signed(files, kind)),
    ])
  );

  console.log("\n### By behaviour group, recursive base\n");
  const unassigned = measured.flatMap(({ files }) => files.filter((file) => !file.group));
  if (unassigned.length) {
    throw new Error(`paths without a group: ${[...new Set(unassigned.map((file) => file.path))].join(", ")}`);
  }
  table(
    ["Group", ...measured.flatMap(({ name }) => [`${name}: paths`, "shipped", "tests"])],
    GROUPS.map(([group]) => [
      group,
      ...measured.flatMap(({ files }) => {
        const own = files.filter((file) => file.group === group);
        return [own.length, signed(own, "shipped"), signed(own, "inline", "test")];
      }),
    ])
  );

  if (options.paths) {
    const { name, files } = measured.at(-1);
    console.log(`\n### Paths, ${name}\n`);
    table(
      ["Path", "Group", "Upstream since the base", "Shipped", "Tests"],
      files.map((file) => [
        code(file.path),
        file.group,
        { same: "now identical", fork: "unchanged", both: "changed" }[file.kind],
        signed([file], "shipped", "other"),
        signed([file], "inline", "test"),
      ])
    );
  }

  if (options.publicApi) {
    publicApi(views, upstream);
  }
}

function parseArguments(argumentsList) {
  const parsed = {
    repo: "vendor/matrix-rust-sdk",
    pin: "HEAD",
    candidate: null,
    upstream: null,
    publicApi: null,
    paths: false,
  };
  const valued = ["--repo", "--pin", "--candidate", "--upstream", "--public-api"];
  for (let index = 0; index < argumentsList.length; index += 1) {
    const argument = argumentsList[index];
    if (valued.includes(argument) && argumentsList[index + 1]) {
      index += 1;
      parsed[argument.slice(2).replace(/-([a-z])/g, (_, letter) => letter.toUpperCase())] = argumentsList[index];
    } else if (argument === "--paths") {
      parsed.paths = true;
    } else {
      console.error(`sdk-fork-delta: unknown argument or missing value: ${argument}`);
      process.exit(2);
    }
  }
  if (!parsed.upstream) {
    console.error("sdk-fork-delta: --upstream SHA is required");
    process.exit(2);
  }
  return parsed;
}

function run(command, args, { cwd = options.repo, input } = {}) {
  const result = spawnSync(command, args, { cwd, input, encoding: "utf8", maxBuffer: 1024 * 1024 * 1024 });
  if (result.status !== 0) {
    throw new Error(`${command} ${args[0]} failed: ${result.stderr?.trim().slice(-2000) || result.error?.message}`);
  }
  return result.stdout;
}

function git(...args) {
  return run("git", args).trimEnd();
}

function commit(revision) {
  return git("rev-parse", "--verify", `${revision}^{commit}`);
}

/** The single merge base, all of them, and the tree of their recursive merge. */
function bases(pin, upstream) {
  const single = git("merge-base", pin, upstream);
  const all = git("merge-base", "--all", pin, upstream).split("\n");
  if (all.length > 2) {
    throw new Error(`${all.length} merge bases: extend this script to fold more than two`);
  }
  const tree = all.length === 1 ? git("rev-parse", `${single}^{tree}`) : git("merge-tree", "--write-tree", ...all);
  return { single, all, tree };
}

function diff(from, to, ...extra) {
  const format = ["--no-ext-diff", "--no-renames", "--no-color", "--src-prefix=a/", "--dst-prefix=b/"];
  return git("-c", "core.quotePath=false", "diff", ...format, ...extra, from, to);
}

/** Entries of a `-z` listing, whose paths are never quoted. */
function entries(output) {
  return output.split("\0").filter(Boolean);
}

/** The path in `diff --git a/PATH b/PATH`; both are the same without renames. */
function headerPath(line) {
  const names = line.slice("diff --git ".length);
  const path = names.slice("a/".length, (names.length - 1) / 2);
  if (names !== `a/${path} b/${path}`) {
    throw new Error(`cannot read the path in: ${line}`);
  }
  return path;
}

function measure(base, pin, upstream) {
  const changedUpstream = new Set(entries(diff(base, upstream, "--name-only", "-z")));
  const differsFromUpstream = new Set(entries(diff(pin, upstream, "--name-only", "-z")));
  const files = new Map();
  for (const entry of entries(diff(base, pin, "--numstat", "-z"))) {
    const [, added, deleted, path] = /^(\S+)\t(\S+)\t(.*)$/s.exec(entry);
    files.set(path, {
      path,
      added: Number(added) || 0,
      deleted: Number(deleted) || 0,
      kind: !differsFromUpstream.has(path) ? "same" : changedUpstream.has(path) ? "both" : "fork",
      group: GROUPS.find(([, pattern]) => pattern.test(path))?.[0],
      lines: {},
    });
  }
  const inlineOld = inlineTestLines(base, files);
  const inlineNew = inlineTestLines(pin, files);
  let path;
  let oldLine;
  let newLine;
  let inHunk = false;
  for (const line of diff(base, pin, "-U0").split("\n")) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (line.startsWith("diff --git ")) {
      path = headerPath(line);
      inHunk = false;
    } else if (hunk) {
      [oldLine, newLine] = [Number(hunk[1]), Number(hunk[2])];
      inHunk = true;
    } else if (inHunk && (line[0] === "+" || line[0] === "-")) {
      const added = line[0] === "+";
      const inline = added ? inlineNew.get(path)?.has(newLine++) : inlineOld.get(path)?.has(oldLine++);
      const kind = fileKind(path) ?? (inline ? "inline" : "shipped");
      const counts = (files.get(path).lines[kind] ??= { added: 0, deleted: 0 });
      counts[added ? "added" : "deleted"] += 1;
    }
  }
  return [...files.values()];
}

/** `test` or `other` for a whole file, undefined for shipped crate source. */
function fileKind(path) {
  if (/(^|\/)tests?\/|(^|[/_])tests?\.rs$|\/integration_tests\.rs$|^testing\//.test(path)) {
    return "test";
  }
  return /^crates\/.*\.(rs|sql|toml)$/.test(path) ? undefined : "other";
}

/** Line numbers inside `#[cfg(test)] mod … { … }` blocks (rustfmt layout). */
function inlineTestLines(revision, files) {
  const sources = [...files.keys()].filter((path) => path.endsWith(".rs") && !fileKind(path));
  const present = new Set(entries(git("ls-tree", "-r", "-z", "--name-only", revision)));
  const result = new Map();
  for (const path of sources.filter((source) => present.has(source))) {
    const lines = git("show", `${revision}:${path}`).split("\n");
    const tests = new Set();
    for (let index = 0; index < lines.length; index += 1) {
      const indent = /^(\s*)#\[cfg\((test|all\(test\b.*)\)\]$/.exec(lines[index])?.[1];
      if (indent === undefined) {
        continue;
      }
      let header = index + 1;
      while (/^\s*(#\[|\/\/)/.test(lines[header] ?? "")) {
        header += 1;
      }
      if (!/^\s*(pub(\(.*?\))? )?mod \w+ \{$/.test(lines[header] ?? "")) {
        continue;
      }
      let end = header;
      while (end < lines.length && lines[end] !== `${indent}}`) {
        end += 1;
      }
      for (let line = index; line <= end; line += 1) {
        tests.add(line + 1);
      }
      index = end;
    }
    result.set(path, tests);
  }
  return result;
}

/** The SDK features that a normal build of this workspace enables, per crate. */
function workspaceFeatures() {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const tree = ["tree", "--locked", "--workspace", "-e", "normal", "--prefix", "none", "-f", "{p}|{f}"];
  const features = new Map();
  for (const line of run("cargo", tree, { cwd: root }).split("\n")) {
    const [, crate, enabled] = /^(\S+) v[^|]*\|(\S*)/.exec(line) ?? [];
    if (API_CRATES.includes(crate)) {
      features.set(crate, enabled);
    }
  }
  return features;
}

function publicApi(views, upstream) {
  const features = workspaceFeatures();
  const directory = resolve(options.publicApi);
  mkdirSync(directory, { recursive: true });
  const listing = (revision, crate) => {
    const enabled = features.get(crate);
    if (enabled === undefined) {
      throw new Error(`this workspace does not build ${crate}`);
    }
    const key = createHash("sha256").update(enabled).digest("hex").slice(0, 8);
    const file = join(directory, `${revision.slice(0, 12)}-${crate}-${key}.txt`);
    if (!existsSync(file)) {
      const source = join(directory, "src", revision.slice(0, 12));
      if (!existsSync(source)) {
        mkdirSync(source, { recursive: true });
        const archive = `${source}.tar`;
        git("archive", "-o", archive, revision);
        run("tar", ["-xf", archive, "-C", source]);
      }
      const selection = ["--no-default-features", ...(enabled ? ["--features", enabled] : [])];
      writeFileSync(file, run("cargo", ["+nightly", "public-api", "-p", crate, ...selection, "-sss"], { cwd: source }));
    }
    return new Set(readFileSync(file, "utf8").split("\n").filter(Boolean));
  };
  console.log("\n### Public API items that upstream does not have\n");
  const rows = API_CRATES.map((crate) => {
    const theirs = listing(upstream, crate);
    return [
      crate,
      ...views.map((view) => {
        const base = listing(view.tree, crate);
        return [...listing(view.pin, crate)].filter((item) => !theirs.has(item) && !base.has(item)).length;
      }),
    ];
  });
  rows.push(["Total", ...views.map((_, index) => rows.reduce((sum, row) => sum + row[index + 1], 0))]);
  table(["Crate", ...views.map((view) => view.name)], rows);
  console.log("\nFeatures:");
  for (const crate of API_CRATES) {
    console.log(`- ${code(crate)}: ${features.get(crate).split(",").filter(Boolean).map(code).join(", ") || "none"}`);
  }
}

function number(value) {
  return value.toLocaleString("en-US");
}

function total(files) {
  const sum = (key) => number(files.reduce((count, file) => count + file[key], 0));
  return `+${sum("added")} −${sum("deleted")}`;
}

function signed(files, ...kinds) {
  const sum = (key) =>
    number(files.reduce((all, { lines }) => all + kinds.reduce((count, kind) => count + (lines[kind]?.[key] ?? 0), 0), 0));
  return `+${sum("added")} −${sum("deleted")}`;
}

function code(text) {
  return `\`${text}\``;
}

function table(header, rows) {
  for (const row of [header, header.map(() => "---"), ...rows]) {
    console.log(`| ${row.join(" | ")} |`);
  }
}
