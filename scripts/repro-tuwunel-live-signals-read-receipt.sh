#!/usr/bin/env bash
# Diagnostic reproducer for issue #2301 (nightly / tuwunel-half; refs #1634):
# Tuwunel `live_signals` `read_receipt_state` failure under 2-CPU contention
# (mirroring 2-vCPU CI runners).
#
# Exact command:
#   for i in 1 2 3 4 5 6; do
#     taskset -c 0,1 node scripts/desktop-headless-local-qa.mjs --run \
#       --server=tuwunel --core --scenario=live_signals \
#       --cargo-profile=ci --timeout-ms=240000
#   done
#
# Observed baseline result: 3/6 RED on 2-CPU contention (`taskset -c 0,1`).
# Failure lines (in `.local-secrets/headless-local-qa/<run>/core-core-stderr.log`):
#   error_class=unknown lane=live_signals stage=read_receipt_state
#   Headless core QA failed: read receipt state: scenario=live_signals expected=live_signals=ok observed=hide_redacted=ok
#
# Usage:
#   bash scripts/repro-tuwunel-live-signals-read-receipt.sh
#
# Optional environment overrides:
#   REPRO_ITERATIONS=6          Number of iterations (default: 6)
#   REPRO_CPUS=0,1              CPU list passed to `taskset -c` (default: 0,1)
#   REPRO_SERVER=tuwunel        Homeserver (`tuwunel` or `synapse`, default: tuwunel)
#   REPRO_CARGO_PROFILE=ci      Cargo profile (`dev`, `ci`, or `release`, default: ci)
#   REPRO_TIMEOUT_MS=240000     Per-stage timeout passed to the QA runner (default: 240000)
#   REPRO_ATTEMPT_TIMEOUT_S=420 Outer wall-clock bound per attempt in seconds (default: 420)
#   REPRO_STOP_ON_FAILURE=1     Stop on first failure (1) or run all iterations (0) (default: 1)

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/.." && pwd)"
QA_OUTPUT_ROOT="${REPO_ROOT}/.local-secrets/headless-local-qa"

ITERATIONS="${REPRO_ITERATIONS:-6}"
CPUS="${REPRO_CPUS:-0,1}"
SERVER="${REPRO_SERVER:-tuwunel}"
CARGO_PROFILE="${REPRO_CARGO_PROFILE:-ci}"
TIMEOUT_MS="${REPRO_TIMEOUT_MS:-240000}"
ATTEMPT_TIMEOUT_S="${REPRO_ATTEMPT_TIMEOUT_S:-420}"
STOP_ON_FAILURE="${REPRO_STOP_ON_FAILURE:-1}"

if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
  sed -n '2,28p' "${BASH_SOURCE[0]}"
  exit 0
fi

if ! command -v taskset >/dev/null 2>&1; then
  echo "repro: taskset is required to pin CPU affinity (${CPUS})" >&2
  exit 2
fi

if ! command -v node >/dev/null 2>&1; then
  echo "repro: node is required to run scripts/desktop-headless-local-qa.mjs" >&2
  exit 2
fi

CMD=(
  taskset -c "${CPUS}"
  node "${REPO_ROOT}/scripts/desktop-headless-local-qa.mjs"
  --run
  "--server=${SERVER}"
  --core
  --scenario=live_signals
  "--cargo-profile=${CARGO_PROFILE}"
  "--timeout-ms=${TIMEOUT_MS}"
)

if command -v timeout >/dev/null 2>&1 && [[ "${ATTEMPT_TIMEOUT_S}" -gt 0 ]]; then
  CMD=(timeout "${ATTEMPT_TIMEOUT_S}" "${CMD[@]}")
fi

cd "${REPO_ROOT}"

passed=0
failed=0

for ((i = 1; i <= ITERATIONS; i++)); do
  echo "=== repro live_signals attempt ${i}/${ITERATIONS} (server=${SERVER}, cpus=${CPUS}, profile=${CARGO_PROFILE}) ==="
  started="$(date +%s)"
  set +e
  "${CMD[@]}"
  status=$?
  set -e
  elapsed="$(( $(date +%s) - started ))"

  if [[ "${status}" -eq 0 ]]; then
    passed=$((passed + 1))
    echo "=== attempt ${i}/${ITERATIONS}: PASS (${elapsed}s) ==="
  else
    failed=$((failed + 1))
    echo "=== attempt ${i}/${ITERATIONS}: FAIL exit=${status} (${elapsed}s) ===" >&2
    if [[ -d "${QA_OUTPUT_ROOT}" ]]; then
      latest_dir="$(ls -1t "${QA_OUTPUT_ROOT}" | grep -F -- "-${SERVER}-live_signals-" | head -n 1 || true)"
      if [[ -n "${latest_dir}" && -f "${QA_OUTPUT_ROOT}/${latest_dir}/core-core-stderr.log" ]]; then
        echo "--- latest core-core-stderr.log (${latest_dir}) ---" >&2
        tail -n 20 "${QA_OUTPUT_ROOT}/${latest_dir}/core-core-stderr.log" >&2
      fi
    fi
    if [[ "${STOP_ON_FAILURE}" == "1" ]]; then
      echo "repro summary: passed=${passed} failed=${failed} stopped_at=${i}/${ITERATIONS}" >&2
      exit "${status}"
    fi
  fi
done

echo "repro summary: passed=${passed} failed=${failed} total=${ITERATIONS}"
if [[ "${failed}" -gt 0 ]]; then
  exit 1
fi
