#!/usr/bin/env bash
cd "$(dirname "$(readlink -f "$0")")"
while IFS=$'\t' read id t c r; do
  [ -s grades/$id.json ] && continue
  ./grade.sh $t runs/$id/repo grades/$id.json >/dev/null 2>grades/$id.err &
  while [ $(jobs -r | wc -l) -ge 1 ]; do wait -n; done
done < ${KEYF:-key.tsv}
wait; echo finished > grades/DONE.${KEYF:-key.tsv}
