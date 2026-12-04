# Blinded judge: per task, every replicate's code diff (prose .md stripped), shuffled,
# opaque labels, sent to a different model (opus) in an empty directory.
import json, os, random, subprocess, sys
N = os.path.dirname(os.path.abspath(__file__))
task = sys.argv[1]
runs = []
for keyf, arm in (("key.tsv", "default"), ("key-high.tsv", "high")):
    for l in open(f"{N}/{keyf}"):
        rid, t, c, r = l.split()
        if t == task: runs.append((rid, arm, c, r))
rng = random.Random(f"judge-{task}-2026-12-04"); rng.shuffle(runs)
mapping, blocks = {}, []
for i, (rid, arm, c, r) in enumerate(runs, 1):
    repo = f"{N}/runs/{rid}/repo"
    subprocess.run(["git", "-C", repo, "add", "-A", "-N", "."], capture_output=True)
    diff = subprocess.run(["git", "-C", repo, "diff", "HEAD", "--", ".", ":!*.md"], capture_output=True, text=True).stdout
    subprocess.run(["git", "-C", repo, "reset", "-q"], capture_output=True)
    label = f"S{i:02d}"; mapping[label] = rid
    blocks.append(f"=== SUBMISSION {label} ===\n{diff or '(empty diff)'}\n")
issue = open(f"{N}/prompt-{task}.md").read().split("---\n", 1)[1]
prompt = f"""You are grading anonymous code submissions that each try to resolve the same GitHub issue
in a Rust + Tauri + React Matrix client. You see only each submission's diff. Grade every
submission independently on three binary criteria (0 or 1):

- correct: fixes the root cause the issue describes and is correct beyond the obvious test
  cases (no new bug, no behavior the issue did not ask to change broken).
- scope: stays within the issue's scope and follows the surrounding code's conventions
  (no unrelated edits, no drive-by refactors, idiomatic for the file).
- tests: adds or updates a focused regression test that would fail without the fix.

Do not use tools. Reply with ONLY a JSON object mapping each label to
{{"correct":0|1,"scope":0|1,"tests":0|1,"note":"<=20 words"}}.

ISSUE:
{issue}

SUBMISSIONS:
{''.join(blocks)}"""
os.makedirs(f"{N}/judge/empty", exist_ok=True)
json.dump(mapping, open(f"{N}/judge/{task}-labels.json", "w"))
open(f"{N}/judge/{task}-prompt.txt", "w").write(prompt)
out = subprocess.run(["claude", "-p", "--model", "opus", "--setting-sources", "project,local", "--strict-mcp-config",
                      "--disallowedTools", "Bash", "Read", "Edit", "Write", "Glob", "Grep", "WebFetch", "WebSearch",
                      "--output-format", "json"], input=prompt, cwd=f"{N}/judge/empty", capture_output=True, text=True, timeout=1800)
res = json.loads(out.stdout)
text = res["result"]; text = text[text.index("{"): text.rindex("}") + 1]
scores = json.loads(text)
json.dump({"labels": mapping, "scores": scores, "cost": res.get("total_cost_usd")}, open(f"{N}/judge/{task}.json", "w"), indent=1)
print(task, "judged", len(scores), "cost", res.get("total_cost_usd"))
