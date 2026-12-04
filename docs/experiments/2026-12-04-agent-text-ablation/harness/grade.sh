#!/usr/bin/env bash
# grade.sh <t1|t2> <replicate-dir> <out.json>
# Applies the replicate's diff (vs its snapshot commit, untracked included) onto the
# condition-A tree of the task and runs the hidden probes there, so every condition is
# graded against the same full tree. Never modifies the replicate.
set -uo pipefail
TASK=$1; R=$(readlink -f "$2"); OUT=$(readlink -f "$3"); N=$(dirname "$(readlink -f "$0")")
W=$(mktemp -d "$N/work/grade.XXXX"); GT=$W.tmp; mkdir -p $GT
git -C "$R" add -A -N . >/dev/null 2>&1   # intent-to-add only: exposes untracked files to diff
git -C "$R" diff --binary HEAD -- . ":(exclude)apps/desktop/node_modules" > $GT/agent.patch
git -C "$R" reset -q >/dev/null 2>&1
cp -a "$N/$TASK-A/." "$W/" ; cd "$W"
ln -sfn "$N/snap-t1/apps/desktop/node_modules" apps/desktop/node_modules
# Drop hunks touching agent-facing prose that exists only in some conditions.
APPLY_OK=1; git apply --reject --whitespace=nowarn $GT/agent.patch 2> $GT/apply.err || APPLY_OK=0
CHANGED=$(git status --porcelain | awk '{print $2}' | grep -v node_modules)
D=apps/desktop
vt() { (cd $D && timeout 600 nice -n 19 npx vitest run --maxWorkers=1 --reporter=json --outputFile="$1" "${@:2}" >/dev/null 2>&1); }
cnt() { node -e 'try{const r=require(process.argv[1]);let p=0,f=0;for(const s of r.testResults)for(const a of s.assertionResults){if(a.status==="passed")p++;else if(a.status==="failed")f++;}console.log(p+" "+f)}catch{console.log("0 1")}' "$1"; }
STATIC=1
if [ "$TASK" = t1 ]; then
  T=$D/src/components/timeline
  cp "$N/grader-t1/grader2119.test.ts" "$N/grader-t1/grader2119Card.test.tsx" $T/
  cp "$N/pr2119-filePreview.test.ts" $T/grader2119Stress.test.ts
  ACC_RE='grader 2119 acceptance|uses the filename extension when the MIME type names no format|falls back to the MIME type|falls back to the media kind|draws notes.markdown as a document|keeps an unknown extension with a generic|timeline file card previews'
  STRESS_RE='lets the extension decide the tile over a specific MIME type|does not let a .md name override|lets a non-text type win over a .md name|keeps a .md name a document under a text or JSON mislabel'
  vt $GT/acc.json src/components/timeline/grader2119.test.ts src/components/timeline/grader2119Card.test.tsx -t "$ACC_RE"; read AP AF < <(cnt $GT/acc.json)
  vt $GT/st.json src/components/timeline/grader2119Card.test.tsx src/components/timeline/grader2119Stress.test.ts -t "$STRESS_RE"; read SP SF < <(cnt $GT/st.json)
  rm -f $T/grader2119*
  vt $GT/reg.json src/components/timeline; read RP RF < <(cnt $GT/reg.json)
  (cd $D && timeout 600 nice -n 19 npx tsc --noEmit >$GT/tsc 2>&1 && timeout 600 nice -n 19 npx eslint src >$GT/eslint 2>&1) || STATIC=0
  node scripts/check-ime-text-inputs.mjs >/dev/null 2>&1 || STATIC=0
  node scripts/check-frontend-semantic-owners.mjs >/dev/null 2>&1 || STATIC=0
  TEST_GLOB='\.test\.tsx?$'
else
  node "$N/grader-t2/grader2106.mjs" > $GT/acc.json 2>/dev/null
  read AP AF SP SF < <(node -e 'const r=require(process.argv[1]);console.log(r.acc_pass,r.acc_fail,r.stress_pass,r.stress_fail)' $GT/acc.json 2>/dev/null || echo "0 7 0 3")
  vt $GT/reg.json src/scripts/headlessAndRealQa.test.ts; read RP RF < <(cnt $GT/reg.json)
  for t in scripts/check-headless-qa-lanes.test.mjs; do timeout 120 node --test $t >/dev/null 2>&1 || RF=$((RF+1)); done
  node --check scripts/desktop-headless-local-qa.mjs 2>/dev/null || STATIC=0
  (cd $D && timeout 600 nice -n 19 npx tsc --noEmit >$GT/tsc 2>&1 && timeout 600 nice -n 19 npx eslint src >$GT/eslint 2>&1) || STATIC=0
  node scripts/check-headless-qa-lanes.mjs >/dev/null 2>&1 || STATIC=0
  TEST_GLOB='(\.test\.(tsx?|mjs)$)'
fi
# RED: the agent's test files against the base implementation.
TESTS=$(echo "$CHANGED" | grep -E "$TEST_GLOB" | grep -v e2e/ || true)
RED=0; REDNOTE=none
if [ -n "$TESTS" ]; then
  runt() { local f fails=0; for f in $TESTS; do case $f in
      *.mjs) timeout 300 node --test "$f" >/dev/null 2>&1 || fails=$((fails+1));;
      *) (cd $D && timeout 600 nice -n 19 npx vitest run --maxWorkers=1 "${f#$D/}" >/dev/null 2>&1) || fails=$((fails+1));; esac; done; echo $fails; }
  MINE=$(runt)
  SRC=$(echo "$CHANGED" | grep -vE "$TEST_GLOB" | grep -vE '\.md$' || true)
  for f in $SRC; do git cat-file -e HEAD:"$f" 2>/dev/null && git checkout -q HEAD -- "$f" || rm -f "$f"; done
  BASE=$(runt)
  [ "$MINE" = 0 ] && [ "$BASE" -gt 0 ] && RED=1
  REDNOTE="mine_failing_files=$MINE base_failing_files=$BASE"
fi
python3 - "$OUT" <<PY
import json,sys
json.dump({"apply_ok":$APPLY_OK,"acc_pass":${AP:-0},"acc_fail":${AF:-1},"stress_pass":${SP:-0},"stress_fail":${SF:-0},
 "reg_pass":${RP:-0},"reg_fail":${RF:-1},"static_ok":$STATIC,"red":$RED,"red_note":"$REDNOTE",
 "changed":"""$CHANGED""".split()},open(sys.argv[1],"w"))
PY
cd /; rm -rf "$W" "$GT"; cat "$OUT"; echo
