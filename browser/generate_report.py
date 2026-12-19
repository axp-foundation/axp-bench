#!/usr/bin/env python3
"""Deterministic report generator for axp-bench browser JSONL trial records.

Reads raw JSONL trial records and emits JSON + Markdown summary tables using
Python standard library modules only.
"""

from __future__ import annotations

import argparse
import json
import math
import random
from collections import defaultdict
from pathlib import Path
from typing import Any

MIB_SECONDS_PER_GIB_HOUR = 3_686_400.0
BOOTSTRAP_ITERATIONS = 1000
BOOTSTRAP_SEED = 42


def percentile_sorted(sorted_vals: list[float], p: float) -> float:
    if not sorted_vals:
        return 0.0
    if len(sorted_vals) == 1:
        return sorted_vals[0]
    clamped = max(0.0, min(1.0, p))
    pos = clamped * (len(sorted_vals) - 1)
    lo = int(math.floor(pos))
    hi = int(math.ceil(pos))
    frac = pos - lo
    return sorted_vals[lo] + (sorted_vals[hi] - sorted_vals[lo]) * frac


def bootstrap_ci95(values: list[float], seed: int = BOOTSTRAP_SEED) -> tuple[float, float]:
    if not values:
        return (0.0, 0.0)
    rng = random.Random(seed)
    n = len(values)
    means: list[float] = []
    for _ in range(BOOTSTRAP_ITERATIONS):
        total = 0.0
        for _ in range(n):
            total += values[rng.randrange(n)]
        means.append(total / n)
    means.sort()
    return (percentile_sorted(means, 0.025), percentile_sorted(means, 0.975))


def load_jsonl(path: Path) -> list[dict[str, Any]]:
    records: list[dict[str, Any]] = []
    with path.open("r", encoding="utf-8") as fh:
        for line in fh:
            stripped = line.strip()
            if not stripped:
                continue
            records.append(json.loads(stripped))
    return records


def summarize_records(records: list[dict[str, Any]]) -> list[dict[str, Any]]:
    groups: dict[tuple[str, str], list[dict[str, Any]]] = defaultdict(list)
    for rec in records:
        if rec.get("warmup", False):
            continue
        key = (str(rec.get("baseline", "unknown")), str(rec.get("fixture", "unknown")))
        groups[key].append(rec)

    rows: list[dict[str, Any]] = []
    for (baseline, fixture), items in sorted(groups.items()):
        durations = sorted(float(r.get("total_ms", r.get("wall_ms", 0.0))) for r in items)
        mem_vals = sorted(
            float(r.get("mib_seconds", r.get("integrated_mib_s", 0.0))) for r in items
        )
        total_mem = sum(mem_vals)
        pass_count = sum(1 for r in items if bool(r.get("passed", False)))
        unsupported_count = sum(1 for r in items if not bool(r.get("supported", True)))
        supported_count = len(items) - unsupported_count
        supported_pass_count = sum(
            1
            for r in items
            if bool(r.get("supported", True)) and bool(r.get("passed", False))
        )
        oom_count = sum(
            1
            for r in items
            if bool(r.get("oom_killed", False)) or int(r.get("oom_events", 0)) > 0
        )
        n = len(items)
        overall_pass_rate = round(pass_count / n, 4) if n else 0.0
        supported_pass_rate = (
            round(supported_pass_count / supported_count, 4) if supported_count else None
        )
        mean_ms = sum(durations) / n if n else 0.0
        ci_lo, ci_hi = bootstrap_ci95(durations)
        passed_mem_vals = [
            float(r.get("mib_seconds", r.get("integrated_mib_s", 0.0)))
            for r in items
            if bool(r.get("passed", False))
        ]
        all_passed_have_mem = all(m > 0.0 for m in passed_mem_vals)
        tasks_per_gib_h = (
            pass_count / (total_mem / MIB_SECONDS_PER_GIB_HOUR)
            if total_mem > 0.0 and all_passed_have_mem
            else None
        )
        rows.append(
            {
                "baseline": baseline,
                "fixture": fixture,
                "n": n,
                "pass_count": pass_count,
                "unsupported_count": unsupported_count,
                "overall_pass_rate": overall_pass_rate,
                "supported_pass_rate": supported_pass_rate,
                "pass_rate": overall_pass_rate,
                "mean_ms": round(mean_ms, 3),
                "median_ms": round(percentile_sorted(durations, 0.5), 3),
                "p95_ms": round(percentile_sorted(durations, 0.95), 3),
                "ci95_low_ms": round(ci_lo, 3),
                "ci95_high_ms": round(ci_hi, 3),
                "median_integrated_mib_s": round(percentile_sorted(mem_vals, 0.5), 4),
                "tasks_per_gib_hour": (
                    round(tasks_per_gib_h, 2) if tasks_per_gib_h is not None else None
                ),
                "oom_count": oom_count,
            }
        )
    return rows


def render_markdown(rows: list[dict[str, Any]]) -> str:
    lines = [
        "# Browser Benchmark Summary",
        "",
        "| Baseline | Fixture | n | Unsupported | Overall Pass | Supported Pass | Median ms | p95 ms | 95% CI ms | Median MiB*s | Tasks/GiB-h | OOM |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: |",
    ]
    for r in rows:
        tpg = f"{r['tasks_per_gib_hour']:.2f}" if r["tasks_per_gib_hour"] is not None else "n/a"
        spr = (
            f"{r['supported_pass_rate']:.2%}"
            if r["supported_pass_rate"] is not None
            else "n/a"
        )
        lines.append(
            f"| {r['baseline']} | {r['fixture']} | {r['n']} | {r['unsupported_count']} "
            f"| {r['overall_pass_rate']:.2%} | {spr} "
            f"| {r['median_ms']:.3f} | {r['p95_ms']:.3f} "
            f"| [{r['ci95_low_ms']:.3f}, {r['ci95_high_ms']:.3f}] "
            f"| {r['median_integrated_mib_s']:.4f} | {tpg} | {r['oom_count']} |"
        )
    lines.append("")
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Regenerate browser benchmark JSON and Markdown summaries from raw JSONL."
    )
    parser.add_argument("--input", required=True, type=Path, help="Input JSONL trial file")
    parser.add_argument("--json-out", required=True, type=Path, help="Output JSON summary path")
    parser.add_argument("--md-out", required=True, type=Path, help="Output Markdown summary path")
    args = parser.parse_args()

    records = load_jsonl(args.input)
    rows = summarize_records(records)
    summary = {
        "schema_version": "1.0",
        "bootstrap_seed": BOOTSTRAP_SEED,
        "bootstrap_iterations": BOOTSTRAP_ITERATIONS,
        "rows": rows,
    }

    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    args.md_out.parent.mkdir(parents=True, exist_ok=True)
    args.md_out.write_text(render_markdown(rows), encoding="utf-8")


if __name__ == "__main__":
    main()
