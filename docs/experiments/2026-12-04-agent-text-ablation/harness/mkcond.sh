#!/usr/bin/env bash
# mkcond.sh <snapdir> <A|B|C>: strip agent-facing text for the condition, squash to one "snapshot" commit.
set -euo pipefail
d=$1; c=$2; H=$(dirname "$(readlink -f "$0")")
cd "$d"
# Agent-facing text outside the routed set (worklogs, plans, reviews, handoffs, skills).
NONDOMAIN=(CHECKPOINT.md llms.txt .agents .claude/skills .opencode .superpowers
  docs/agents/environment.md docs/agents/verification.md docs/agents/qa-lanes.md
  docs/agents/troubleshooting.md docs/agents/history.md docs/agents/plans.md
  docs/superpowers docs/plans docs/worklogs docs/reviews docs/qa docs/upstream docs/design
  docs/experiments docs/research docs/spikes docs/test-reports docs/releases
  docs/development.md docs/README.md docs/windows-updater-worklog.md docs/help-maintenance.md)
DOMAIN=(REPOSITORY_RULES.md docs/agents docs/policies docs/architecture docs/security)
case $c in
  A) ;;
  B) git rm -rq --ignore-unmatch "${NONDOMAIN[@]}"; cp "$H/AGENTS.B.md" AGENTS.md ;;
  C) git rm -rq --ignore-unmatch "${NONDOMAIN[@]}" "${DOMAIN[@]}"; cp "$H/AGENTS.C.md" AGENTS.md ;;
  *) echo bad; exit 2;;
esac
git add -A
git -c user.name=snap -c user.email=snap@localhost commit -q --amend -m snapshot
git reflog expire --expire=now --all; git gc -q --prune=now
echo "$c $(git rev-parse --short HEAD) $(git ls-files | grep -cE '\.md$') md files"
