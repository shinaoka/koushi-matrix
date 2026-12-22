#!/bin/sh
# Long-timeline sweep: 3 alternating runs per size.
cd "$(dirname "$0")"
for n in 10000 100000 500000; do
  UI_COMPARE_N=$n OUT=results/raw-$n.jsonl ./bench.sh 3 > results/summary-$n.md 2>>results/long.err
done
touch results/long.done
