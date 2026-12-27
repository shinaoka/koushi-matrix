#!/usr/bin/env node
//
// Create the hidden draft release for the desktop installers, or resume from an
// existing draft (#p240.1). A re-run of the publish job must not call
// `gh release create` again (GitHub answers 422 already_exists); when the draft
// for this tag is already there, only the assets are uploaded, with --clobber
// so an already-uploaded asset is replaced instead of rejected.
//
//   no release for tag      -> gh release create --draft ... <assets>
//   existing draft release  -> gh release upload --clobber <assets>
//   existing published      -> fail (a published release is never rewritten)
//   existing draft other SHA -> fail (never publish a draft built from another commit)

import { spawnSync } from "node:child_process";

function fail(message) {
  console.error(message);
  process.exit(1);
}

function parseArgs(argv) {
  const options = { prerelease: false, assets: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--prerelease") {
      options.prerelease = true;
    } else if (arg === "--forbid-macos-assets") {
      options.forbidMacosAssets = true;
    } else if (arg === "--forbid-linux-assets") {
      options.forbidLinuxAssets = true;
    } else if (arg === "--forbid-windows-assets") {
      options.forbidWindowsAssets = true;
    } else if (arg === "--asset") {
      const value = argv[i + 1];
      if (value === undefined) fail("missing --asset value");
      options.assets.push(value);
      i += 1;
    } else if (arg.startsWith("--")) {
      const key = arg.slice(2);
      const value = argv[i + 1];
      if (value === undefined) fail(`missing ${arg} value`);
      options[key] = value;
      i += 1;
    } else {
      fail(`unexpected argument: ${arg}`);
    }
  }
  for (const name of ["repo", "tag", "target", "version", "notes-file"]) {
    if (!options[name]) fail(`missing --${name}`);
  }
  if (options.assets.length === 0) fail("missing --asset");
  return options;
}

function gh(args) {
  const result = spawnSync("gh", args, { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  if (result.error) fail(`failed to run gh: ${result.error.message}`);
  return result;
}

function findRelease(repo, tag) {
  // Keep only the matching release in the child process stdout buffer.
  const filter = `.[] | select(.tag_name == ${JSON.stringify(tag)}) | {draft, targetCommitish: .target_commitish, assets: [.assets[].name]}`;
  const result = gh(["api", "--paginate", `repos/${repo}/releases`, "--jq", filter]);
  if (result.status !== 0) fail(result.stderr || `gh api failed for ${repo}/releases`);
  const release = result.stdout.trim();
  return release ? JSON.parse(release) : undefined;
}

const options = parseArgs(process.argv.slice(2));
const existing = findRelease(options.repo, options.tag);

if (existing && !existing.draft) {
  fail(`release ${options.tag} is already published; refusing to rewrite it`);
}
if (existing && existing.targetCommitish !== options.target) {
  fail(
    `draft release ${options.tag} targets ${existing.targetCommitish}, not ${options.target}; refusing to mix assets from another commit`
  );
}

function isLinuxAsset(name) {
  return name.startsWith("Koushi-linux-") || name.startsWith("koushi-matrix-bin-");
}

if (options.forbidMacosAssets && existing?.assets.some((name) => name.startsWith("Koushi-macos-"))) {
  fail(`release ${options.tag} already has macOS files, but macos is off`);
}
if (options.forbidLinuxAssets && existing?.assets.some(isLinuxAsset)) {
  fail(`release ${options.tag} already has Linux files, but linux is off`);
}
if (options.forbidWindowsAssets && existing?.assets.some((name) => name.startsWith("Koushi-windows-"))) {
  fail(`release ${options.tag} already has Windows files, but windows is off`);
}

let result;
if (existing) {
  console.log(`draft release ${options.tag} already exists; uploading assets only`);
  result = gh([
    "release",
    "upload",
    options.tag,
    "--repo",
    options.repo,
    "--clobber",
    ...options.assets
  ]);
} else {
  const args = [
    "release",
    "create",
    options.tag,
    "--repo",
    options.repo,
    "--target",
    options.target,
    "--title",
    `Koushi ${options.version}`,
    "--draft",
    "--generate-notes",
    "--notes-file",
    options["notes-file"]
  ];
  if (options.prerelease) args.push("--prerelease");
  args.push(...options.assets);
  result = gh(args);
}

if (result.status !== 0) fail(result.stderr || `gh release command failed for ${options.tag}`);
