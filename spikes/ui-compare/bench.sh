#!/bin/sh
# Paired windowed benchmark: alternates the two adapters N times on this
# machine (default N=7) and appends one JSON line per run to results/raw.jsonl.
#   cargo build --release -p rune-adapter -p gpui-adapter
#   ./bench.sh [N]
set -eu
cd "$(dirname "$0")"
N="${1:-7}"
TARGET="${CARGO_TARGET_DIR:-$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')}"
OUT="${OUT:-results/raw.jsonl}"
: > "$OUT"
i=1
while [ "$i" -le "$N" ]; do
  for fw in rune-adapter gpui-adapter; do
    # /usr/bin/time -l (macOS) reports peak resident set size in bytes.
    LOG=$(mktemp)
    JSON=$( { /usr/bin/time -l "$TARGET/release/$fw" --bench 2>"$LOG"; } | tail -1)
    PEAK=$(awk '/maximum resident set size/ {print int($1/1024)}' "$LOG")
    rm -f "$LOG"
    echo "$JSON" | python3 -c "import json,sys;d=json.loads(sys.stdin.read());d['peak_rss_kb']=$PEAK;d['run']=$i;print(json.dumps(d))" >> "$OUT"
  done
  i=$((i + 1))
done
python3 summarize.py "$OUT"
