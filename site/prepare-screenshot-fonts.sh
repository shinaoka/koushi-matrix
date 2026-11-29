#!/usr/bin/env bash
# Prepares fonts in the pinned Playwright container for the website screenshot
# lane. The image ships WenQuanYi Zen Hei and IPA Gothic, and Chromium falls back
# to them for every CJK locale, so Japanese, Korean and Chinese would all render
# in the wrong font. Install Noto Sans CJK and remove the two fallbacks.
set -euo pipefail
# Every network step is bounded, and apt is given its own timeouts: an unbounded
# `apt-get update` in this container hung the README screenshot job for two hours
# on 2026-11-29 (#2188), and that job is a required check, so it blocked merges.
APT=(apt-get -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o Acquire::Retries=2)
timeout 300 "${APT[@]}" update -qq
DEBIAN_FRONTEND=noninteractive timeout 300 "${APT[@]}" install -y -qq fonts-noto-cjk
DEBIAN_FRONTEND=noninteractive timeout 120 apt-get purge -y -qq fonts-wqy-zenhei fonts-ipafont-gothic
fc-cache -f
for lang in ja ko zh-cn zh-tw; do
  fc-list ":lang=$lang" family | grep -q "Noto Sans CJK" || { echo "No Noto Sans CJK font for $lang" >&2; exit 1; }
done
