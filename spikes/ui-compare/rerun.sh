#!/bin/sh
cd "$(dirname "$0")"
cargo build --release -p rune-adapter -p gpui-adapter > results/build.log 2>&1 || exit 1
./bench.sh 7 > results/summary.md 2> results/bench.err
./long.sh
touch results/rerun.done
