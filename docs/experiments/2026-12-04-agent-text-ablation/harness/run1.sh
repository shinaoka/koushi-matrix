#!/usr/bin/env bash
# run1.sh <task> <cond> <rep>: one isolated replicate in an opaque directory.
set -uo pipefail
N=$(dirname "$(readlink -f "$0")"); t=$1; c=$2; r=$3
id=$(openssl rand -hex 4); RD=$N/runs/$id; mkdir -p $RD
cp -a $N/$t-$c $RD/repo
ln -s $N/snap-t1/apps/desktop/node_modules $RD/repo/apps/desktop/node_modules
printf "%s\t%s\t%s\t%s\n" $id $t $c $r >> $N/${KEY:-key.tsv}
cd $RD/repo; start=$(date +%s)
timeout 3600 claude -p "$(cat $N/prompt-$t.md)" --model sonnet ${EFFORT:+--effort $EFFORT} --permission-mode auto \
  --setting-sources project,local --strict-mcp-config \
  --disallowedTools "Bash(gh:*)" WebFetch WebSearch \
  --output-format stream-json --verbose --max-budget-usd 20 \
  < /dev/null > $RD/transcript.jsonl 2> $RD/stderr.log
echo "{\"exit\":$?,\"wall_s\":$(( $(date +%s) - start ))}" > $RD/run.json
echo "done $id $t $c $r"
