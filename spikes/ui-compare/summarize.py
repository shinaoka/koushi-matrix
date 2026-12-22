#!/usr/bin/env python3
"""Reduces results/raw.jsonl to medians per framework (markdown table)."""
import json, statistics as st, sys

rows = [json.loads(l) for l in open(sys.argv[1] if len(sys.argv) > 1 else "results/raw.jsonl") if l.strip()]
fws = sorted({r["framework"] for r in rows})
metrics = [
    ("first_frame_ms", "Time to first frame (ms)"),
    ("idle_rss_kb", "Idle RSS (KiB)"),
    ("peak_rss_kb", "Peak RSS (KiB)"),
    ("frame_p50_ms", "Scroll frame interval p50 (ms)"),
    ("frame_p95_ms", "Scroll frame interval p95 (ms)"),
    ("frame_max_ms", "Scroll frame interval max (ms)"),
    ("pdf_first_page_ms", "PDF first page (ms)"),
]
print(f"| Metric | " + " | ".join(f"{f} median (min–max, n={sum(r['framework']==f for r in rows)})" for f in fws) + " |")
print("|---|" + "---|" * len(fws))
for key, label in metrics:
    cells = []
    for f in fws:
        v = [r[key] for r in rows if r["framework"] == f]
        cells.append(f"{st.median(v):.1f} ({min(v):.1f}–{max(v):.1f})")
    print(f"| {label} | " + " | ".join(cells) + " |")
cells = []
for f in fws:
    v = [z for r in rows if r["framework"] == f for z in r["zoom_ms"]]
    cells.append(f"{st.median(v):.1f} ({min(v):.1f}–{max(v):.1f})")
print("| Zoom step to next frame (ms) | " + " | ".join(cells) + " |")
