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
// Usage (the SDK checkout needs the pins and upstream `main` fetched):
//   git -C vendor/matrix-rust-sdk fetch \
//     https://github.com/matrix-org/matrix-rust-sdk.git main
//   node scripts/sdk-fork-delta.mjs --upstream SHA [--old-pin SHA] [--pin SHA]
//     [--repo DIR] [--public-api DIR] [--paths]
//
// `--public-api DIR` also compares `cargo public-api` listings (needs that
// subcommand and a nightly toolchain). Listings are kept in DIR and reused.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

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

const API_CRATES = [
  ["matrix-sdk-common", []],
  ["matrix-sdk-base", ["--features", "e2e-encryption,experimental-send-custom-to-device"]],
  ["matrix-sdk-crypto", ["--features", "automatic-room-key-forwarding,experimental-send-custom-to-device"]],
  ["matrix-sdk-sqlite", ["--features", "bundled,crypto-store,event-cache-store,state-store"]],
  ["matrix-sdk-search", []],
  [
    "matrix-sdk",
    [
      "--no-default-features",
      "--features",
      "automatic-room-key-forwarding,bundled-sqlite,e2e-encryption,experimental-search,experimental-send-custom-to-device,sqlite",
    ],
  ],
  ["matrix-sdk-ui", ["--no-default-features"]],
];

const options = parseArguments(process.argv.slice(2));

try {
  main();
} catch (error) {
  console.error(`sdk-fork-delta: ${error.message}`);
  process.exit(1);
}

function main() {
  const upstream = commit(options.upstream);
  const pins = [["proposed pin", commit(options.pin)]];
  if (options.oldPin) {
    pins.unshift(["old pin", commit(options.oldPin)]);
  }
  console.log(`- upstream: \`${upstream}\``);
  for (const [name, pin] of pins) {
    console.log(`- ${name}: \`${pin}\``);
  }

  const views = pins.map(([name, pin]) => ({ name, pin, ...bases(pin, upstream) }));
  for (const view of views) {
    console.log(`- ${view.name}: merge base \`${view.single}\`; all merge bases ${view.all.map(code).join(", ")}; recursive base tree \`${view.tree}\``);
  }

  for (const [title, baseOf] of [
    ["Against the single merge base", (view) => view.single],
    ["Against the recursive base (what the fork itself changed)", (view) => view.tree],
  ]) {
    console.log(`\n### ${title}\n`);
    table(
      ["Pin", "Paths", "Lines", "Same as upstream", "Changed by the fork only", "Changed by both"],
      views.map((view) => {
        const delta = measure(baseOf(view), view.pin, upstream);
        const of = (kind) => cell(delta.filter((file) => !kind || file.kind === kind));
        const [paths, lines] = of();
        return [view.name, paths, lines, ...["same", "fork", "both"].map((kind) => of(kind).join(" paths, "))];
      })
    );
  }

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
    oldPin: null,
    upstream: null,
    publicApi: null,
    paths: false,
  };
  const valued = ["--repo", "--pin", "--old-pin", "--upstream", "--public-api"];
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
  return git("-c", "core.quotePath=false", "diff", "--no-ext-diff", "--no-renames", "--no-color", ...extra, from, to);
}

function measure(base, pin, upstream) {
  const changedUpstream = new Set(diff(base, upstream, "--name-only").split("\n"));
  const differsFromUpstream = new Set(diff(pin, upstream, "--name-only").split("\n"));
  const files = new Map();
  for (const line of diff(base, pin, "--numstat").split("\n").filter(Boolean)) {
    const [added, deleted, path] = line.split("\t");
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
      path = line.slice(line.lastIndexOf(" b/") + 3);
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
  const present = new Set(git("ls-tree", "-r", "--name-only", revision).split("\n"));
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

function publicApi(views, upstream) {
  const directory = resolve(options.publicApi);
  mkdirSync(directory, { recursive: true });
  const listing = (revision, crate, features) => {
    const file = join(directory, `${revision.slice(0, 12)}-${crate}.txt`);
    if (!existsSync(file)) {
      const source = join(directory, "src", revision.slice(0, 12));
      if (!existsSync(source)) {
        mkdirSync(source, { recursive: true });
        const archive = `${source}.tar`;
        git("archive", "-o", archive, revision);
        run("tar", ["-xf", archive, "-C", source]);
      }
      writeFileSync(file, run("cargo", ["+nightly", "public-api", "-p", crate, ...features, "-sss"], { cwd: source }));
    }
    return new Set(readFileSync(file, "utf8").split("\n").filter(Boolean));
  };
  console.log("\n### Public API items that upstream does not have\n");
  const rows = API_CRATES.map(([crate, features]) => {
    const theirs = listing(upstream, crate, features);
    return [
      crate,
      ...views.map((view) => {
        const base = listing(view.tree, crate, features);
        return [...listing(view.pin, crate, features)].filter((item) => !theirs.has(item) && !base.has(item)).length;
      }),
    ];
  });
  rows.push(["Total", ...views.map((_, index) => rows.reduce((sum, row) => sum + row[index + 1], 0))]);
  table(["Crate", ...views.map((view) => view.name)], rows);
}

function cell(files) {
  const sum = (key) => files.reduce((total, file) => total + file[key], 0);
  return [files.length, `+${sum("added")} −${sum("deleted")}`];
}

function signed(files, ...kinds) {
  const sum = (key) =>
    files.reduce((total, { lines }) => total + kinds.reduce((count, kind) => count + (lines[kind]?.[key] ?? 0), 0), 0);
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
