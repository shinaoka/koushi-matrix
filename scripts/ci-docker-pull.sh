#!/usr/bin/env bash
# Pulls a Docker image in CI with a per-attempt timeout and retries.
#
# GitHub Actions' job-level `container:` directive runs a single unbounded,
# un-retried `docker pull` inside Initialize containers. When one layer stream
# from mcr.microsoft.com stalls or degrades severely (observed on run
# 49309381223 / job 151722502889, where layer 74b3a9973195 stalled for the
# full 15-minute job timeout while a parallel runner pulled the same image in
# 19 seconds), the job fails without ever opening a fresh connection.
#
# Bounding each pull with `timeout` aborts a stalled attempt while Docker keeps
# already-completed layers in its local store, so the next attempt resumes over
# a fresh connection.
set -euo pipefail

if [[ $# -ne 1 || -z "$1" ]]; then
  echo "Usage: $0 <image>" >&2
  exit 2
fi

IMAGE="$1"
DOCKER_BIN="${KOUSHI_CI_DOCKER:-docker}"
ATTEMPTS="${KOUSHI_CI_DOCKER_PULL_ATTEMPTS:-3}"
TIMEOUT_SECS="${KOUSHI_CI_DOCKER_PULL_TIMEOUT_SECS:-180}"
KILL_AFTER_SECS="${KOUSHI_CI_DOCKER_PULL_KILL_AFTER_SECS:-15}"
RETRY_DELAY_SECS="${KOUSHI_CI_DOCKER_PULL_RETRY_DELAY_SECS:-5}"

if ! [[ "$ATTEMPTS" =~ ^[1-9][0-9]*$ ]]; then
  echo "Invalid KOUSHI_CI_DOCKER_PULL_ATTEMPTS: '$ATTEMPTS' (expected positive integer)" >&2
  exit 2
fi
if ! [[ "$TIMEOUT_SECS" =~ ^[1-9][0-9]*$ ]]; then
  echo "Invalid KOUSHI_CI_DOCKER_PULL_TIMEOUT_SECS: '$TIMEOUT_SECS' (expected positive integer)" >&2
  exit 2
fi
if ! [[ "$KILL_AFTER_SECS" =~ ^[1-9][0-9]*$ ]]; then
  echo "Invalid KOUSHI_CI_DOCKER_PULL_KILL_AFTER_SECS: '$KILL_AFTER_SECS' (expected positive integer)" >&2
  exit 2
fi
if ! [[ "$RETRY_DELAY_SECS" =~ ^[0-9]+$ ]]; then
  echo "Invalid KOUSHI_CI_DOCKER_PULL_RETRY_DELAY_SECS: '$RETRY_DELAY_SECS' (expected non-negative integer)" >&2
  exit 2
fi

if [[ -n "${KOUSHI_CI_TIMEOUT:-}" ]]; then
  TIMEOUT_BIN="$KOUSHI_CI_TIMEOUT"
elif command -v timeout >/dev/null 2>&1; then
  TIMEOUT_BIN="timeout"
elif command -v gtimeout >/dev/null 2>&1; then
  TIMEOUT_BIN="gtimeout"
else
  echo "Missing GNU timeout binary (timeout or gtimeout)" >&2
  exit 1
fi

attempt=1
last_status=0
while (( attempt <= ATTEMPTS )); do
  echo "Pulling ${IMAGE} (attempt ${attempt}/${ATTEMPTS}, timeout ${TIMEOUT_SECS}s)..."
  set +e
  "$TIMEOUT_BIN" --kill-after="${KILL_AFTER_SECS}" "${TIMEOUT_SECS}" "$DOCKER_BIN" pull "$IMAGE"
  last_status=$?
  set -e

  if [[ "$last_status" -eq 0 ]]; then
    exit 0
  fi

  if [[ "$last_status" -eq 124 || "$last_status" -eq 137 ]]; then
    echo "Pull of ${IMAGE} timed out after ${TIMEOUT_SECS}s on attempt ${attempt}/${ATTEMPTS} (exit ${last_status})." >&2
  else
    echo "Pull of ${IMAGE} failed on attempt ${attempt}/${ATTEMPTS} (exit ${last_status})." >&2
  fi

  if (( attempt < ATTEMPTS )) && (( RETRY_DELAY_SECS > 0 )); then
    delay=$(( RETRY_DELAY_SECS * attempt ))
    echo "Retrying pull of ${IMAGE} in ${delay}s..." >&2
    sleep "$delay"
  fi
  attempt=$(( attempt + 1 ))
done

exit "$last_status"
