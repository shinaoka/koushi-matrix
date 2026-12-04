# Per-file: which condition-C removals are referenced by files that stay.
import subprocess, os, re, json, sys, collections
R = sys.argv[1]; os.chdir(R)
REMOVE = ["llms.txt", "docs/agents", "docs/superpowers", "docs/plans", "docs/worklogs", "docs/reviews", "docs/qa",
  "docs/upstream", "docs/design", "docs/research", "docs/spikes", "docs/test-reports", "docs/releases",
  "docs/development.md", "docs/README.md", "docs/windows-updater-worklog.md", "docs/help-maintenance.md",
  "REPOSITORY_RULES.md", "docs/policies", "docs/architecture", "docs/security"]
ls = lambda *a: [f for f in subprocess.run(["git", "ls-files", "-z", "--", *a], capture_output=True).stdout.decode().split("\0") if f]
cand = set(ls(*REMOVE))
kept = [f for f in ls() if f not in cand and not f.startswith("vendor/") and not f.startswith("docs/experiments/")
        and f != "AGENTS.md" and f != "CLAUDE.md"]
text = {}
for f in kept:
    try:
        b = open(f, "rb").read()
        if b"\0" in b[:4096] or len(b) > 3_000_000: continue
        text[f] = b.decode("utf8", "replace")
    except (IsADirectoryError, FileNotFoundError): pass
READ = re.compile(r"readFileSync|readFile\(|include_str!|read_to_string|fs\.read|open\(|existsSync|Path\(|join\(")
out = {}
for c in sorted(cand):
    base = os.path.basename(c); refs = []
    for f, t in text.items():
        if c in t: refs.append(f)
        elif f.endswith(".md") and base in t and re.search(r"\]\([^)]*" + re.escape(base), t): refs.append(f + " (md-rel)")
    kind = "unreferenced"
    if refs:
        code = [r for r in refs if not r.endswith(".md") and not r.endswith("(md-rel)")]
        reads = [r for r in code if any(READ.search(l) for l in text[r].splitlines() if c in l) or r.endswith((".test.ts", ".test.mjs", ".test.tsx")) and c in text[r]]
        kind = "read" if reads else ("cited-code" if code else "linked-md")
    out[c] = dict(kind=kind, bytes=os.path.getsize(c), refs=refs[:8])
json.dump(out, open(sys.argv[2], "w"), indent=1)
cnt = collections.Counter(); by = collections.Counter()
for c, v in out.items(): cnt[v["kind"]] += 1; by[v["kind"]] += v["bytes"]
for k in cnt: print(k, cnt[k], by[k])
