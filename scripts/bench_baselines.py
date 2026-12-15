#!/usr/bin/env python3
"""Criterion baseline store for the nightly bench workflow (F12-05).

Committed baselines live under ``benches/baselines/<bench-id>/nightly/``
(mirroring ``target/criterion/<bench-id>/nightly/``; only ``sample.json``
and ``estimates.json`` are kept — the two files criterion needs for
``--baseline`` comparisons).

Usage:
  bench_baselines.py materialize   # committed baselines -> target/criterion
  bench_baselines.py save          # target/criterion/**/nightly -> committed

The nightly workflow materializes before running (so `--baseline nightly`
comparisons have something to compare against) and a maintainer runs `save`
after reviewing a green run, then commits the refreshed seeds.
"""

import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
STORE = ROOT / "benches" / "baselines"
TARGET = ROOT / "target" / "criterion"
BASELINE_NAME = "nightly"
KEEP_FILES = ("sample.json", "estimates.json")


def materialize() -> int:
    if not STORE.is_dir():
        print("no committed baselines yet; starting fresh")
        return 0
    copied = 0
    for src in sorted(STORE.rglob("*")):
        if src.is_file() and src.name in KEEP_FILES:
            dst = TARGET / src.relative_to(STORE)
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            copied += 1
    print(f"materialized {copied} baseline files into {TARGET}")
    return 0


def save() -> int:
    if not TARGET.is_dir():
        print(f"no criterion output at {TARGET}", file=sys.stderr)
        return 2
    copied = 0
    for estimates in sorted(TARGET.rglob(f"{BASELINE_NAME}/estimates.json")):
        nightly_dir = estimates.parent
        rel = nightly_dir.relative_to(TARGET)
        for name in KEEP_FILES:
            src = nightly_dir / name
            if not src.is_file():
                print(f"warning: {src} missing, skipping {rel}", file=sys.stderr)
                continue
            dst = STORE / rel / name
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            copied += 1
    print(f"saved {copied} baseline files into {STORE}")
    return 0 if copied else 2


def main(argv) -> int:
    if len(argv) != 2 or argv[1] not in ("materialize", "save"):
        print(__doc__, file=sys.stderr)
        return 2
    return materialize() if argv[1] == "materialize" else save()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
