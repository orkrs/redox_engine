#!/usr/bin/env python3
"""Nightly bench trend: append today's means, draw the trend, flag regressions.

Reads ``target/criterion/<bench-id>/nightly/estimates.json`` (written by
``cargo bench --save-baseline nightly``), appends one JSONL row per bench to
``docs/benchmarks/trend.jsonl`` and regenerates ``docs/benchmarks/trend.svg``
(one normalized line per bench, first observation = 100%).

Regression rule (noise-tolerant by design): when a bench has >= 14 points,
compare the median of the last 7 runs against the median of the 7 before
them; a >10pct worsening is flagged. Flags are warnings (exit 0) unless
``--strict`` is passed — GitHub-hosted runners are shared and noisy, and a
gate that cries wolf gets disabled. GPU-only ignored measurements cannot run
in CI; they are listed as SKIPPED so they stay visible (F12-05).

Environment: BENCH_COMMIT (defaults to `git rev-parse --short HEAD`),
BENCH_DATE (defaults to today, UTC, YYYY-MM-DD).
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = ROOT / "target" / "criterion"
TREND_JSONL = ROOT / "docs" / "benchmarks" / "trend.jsonl"
TREND_SVG = ROOT / "docs" / "benchmarks" / "trend.svg"

# Ignored GPU measurement suites (need a Vulkan adapter; CI has none).
SKIPPED_GPU = [
    "redox_render gpu_skinning::threshold_bench",
    "redox_render gpu_skinning::timing_100_characters_cpu_vs_gpu",
    "redox_render object_count_bench",
    "redox_render gi_bench / gi_cards_bench",
    "redox_render velocity_cost / tsr / motion_blur_spread",
    "redox_render vg_dag_frame / wave7_gpu / sss_gpu / fog_shafts_gpu",
]


def current_commit() -> str:
    env = os.environ.get("BENCH_COMMIT")
    if env:
        return env
    try:
        out = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            capture_output=True, text=True, cwd=ROOT, check=False,
        )
        return out.stdout.strip() or "unknown"
    except OSError:
        return "unknown"


def collect_means():
    means = {}
    if not TARGET.is_dir():
        return means
    for estimates in sorted(TARGET.rglob("nightly/estimates.json")):
        bench_id = str(estimates.parent.parent.relative_to(TARGET))
        try:
            data = json.loads(estimates.read_text(encoding="utf-8"))
            means[bench_id] = float(data["mean"]["point_estimate"])
        except (KeyError, TypeError, ValueError, OSError) as exc:
            print(f"warning: skipping {estimates}: {exc}", file=sys.stderr)
    return means


def load_history():
    history = {}
    if TREND_JSONL.is_file():
        for line in TREND_JSONL.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line:
                continue
            row = json.loads(line)
            history.setdefault(row["bench"], []).append(row)
    return history


def regressions(history):
    flagged = []
    for bench, rows in sorted(history.items()):
        if len(rows) < 14:
            continue
        values = [r["mean_ns"] for r in rows]
        recent = statistics.median(values[-7:])
        previous = statistics.median(values[-14:-7])
        if previous > 0 and recent > previous * 1.10:
            flagged.append((bench, previous, recent, (recent / previous - 1) * 100))
    return flagged


def write_svg(history, path):
    series = {b: [r["mean_ns"] for r in rows] for b, rows in sorted(history.items()) if rows}
    width, height = 1100, 420
    pad_l, pad_r, pad_t, pad_b = 70, 20, 30, 40
    lo, hi = 0.8, 1.25
    max_points = max((len(v) for v in series.values()), default=0)
    if max_points < 2:
        max_points = 2
    colors = [
        "#4da3ff", "#ff9f43", "#2ed573", "#ff6b81", "#eccc68", "#7bed9f",
        "#70a1ff", "#ffa502", "#ff6348", "#5352ed", "#2ed573", "#e84118",
    ]

    def x(i):
        return pad_l + (width - pad_l - pad_r) * i / (max_points - 1)

    def y(value):
        frac = (min(max(value, lo), hi) - lo) / (hi - lo)
        return height - pad_b - frac * (height - pad_t - pad_b)

    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
        f'viewBox="0 0 {width} {height}" font-family="monospace" font-size="11">',
        f'<rect width="100%" height="100%" fill="#11131a"/>',
        f'<text x="{pad_l}" y="18" fill="#ccc">bench trend (normalized, first point = 100%; band 80%-125%)</text>',
    ]
    for frac in (0.8, 0.9, 1.0, 1.1, 1.25):
        parts.append(
            f'<line x1="{pad_l}" y1="{y(frac):.1f}" x2="{width - pad_r}" y2="{y(frac):.1f}" '
            f'stroke="#333" stroke-dasharray="3 3"/>'
            f'<text x="{pad_l - 6}" y="{y(frac) + 4:.1f}" fill="#888" text-anchor="end">{int(frac * 100)}%</text>'
        )
    legend_y = height - 22
    for index, (bench, values) in enumerate(series.items()):
        color = colors[index % len(colors)]
        base = values[0] or 1.0
        points = " ".join(f"{x(i):.1f},{y(v / base):.1f}" for i, v in enumerate(values))
        parts.append(f'<polyline fill="none" stroke="{color}" stroke-width="1.6" points="{points}"/>')
        label_x = pad_l + (index % 4) * 260
        label_y = legend_y - (index // 4) * 14
        parts.append(f'<text x="{label_x}" y="{label_y}" fill="{color}">{bench[-48:]}</text>')
    parts.append("</svg>")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(parts) + "\n", encoding="utf-8")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--strict", action="store_true",
                        help="exit 1 when a >10pct median regression is flagged")
    parser.add_argument("--dry-run", action="store_true",
                        help="report without appending to the trend file")
    args = parser.parse_args(argv)

    means = collect_means()
    if not means:
        print(f"error: no nightly estimates under {TARGET}", file=sys.stderr)
        return 2
    today = os.environ.get("BENCH_DATE") or date.today().isoformat()
    commit = current_commit()

    history = load_history()
    if not args.dry_run:
        TREND_JSONL.parent.mkdir(parents=True, exist_ok=True)
        with TREND_JSONL.open("a", encoding="utf-8") as fh:
            for bench, mean in sorted(means.items()):
                row = {"date": today, "commit": commit, "bench": bench, "mean_ns": mean}
                fh.write(json.dumps(row, sort_keys=True) + "\n")
                history.setdefault(bench, []).append(row)
        write_svg(history, TREND_SVG)

    flagged = regressions(history)
    for bench, previous, recent, pct in flagged:
        print(f"REGRESSION {bench}: median {previous:.0f} -> {recent:.0f} ns ({pct:+.1f}%)")
    print("SKIPPED (GPU, needs a Vulkan adapter):")
    for item in SKIPPED_GPU:
        print(f"  - {item}")
    total = sum(len(rows) for rows in history.values())
    print(f"recorded {len(means)} benches ({total} trend points total)")
    return 1 if (args.strict and flagged) else 0


if __name__ == "__main__":
    sys.exit(main())
