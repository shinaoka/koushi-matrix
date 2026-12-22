#!/bin/sh
cd "$(dirname "$0")"
rm -f results/rerun.done results/raw*.jsonl results/long.err
cargo build --release -p rune-adapter -p gpui-adapter > results/build.log 2>&1 || exit 1
./bench.sh 7 > results/summary.md 2> results/bench.err
./long.sh
: > results/measure-all.txt
for n in 10000 100000; do
  for i in 1 2 3; do
    echo "n=$n $(UI_COMPARE_N=$n UI_COMPARE_MEASURE_ALL=1 ../../target/release/gpui-adapter --bench 2>/dev/null | tail -1)" >> results/measure-all.txt
  done
done
touch results/rerun.done
