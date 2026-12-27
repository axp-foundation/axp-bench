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


def _parse_non_negative_finite(val: Any) -> float | None:
    if val is None or isinstance(val, bool):
        return None
    try:
        num = float(val)
    except (TypeError, ValueError):
        return None
    if not math.isfinite(num) or num < 0.0:
        return None
    return num


def _md_cell(val: Any) -> str:
    return (
        str(val)
        .replace("\r\n", " ")
        .replace("\r", " ")
        .replace("\n", " ")
        .replace("|", "\\|")
    )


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


def _round(value: float | None, digits: int) -> float | None:
    return None if value is None else round(value, digits)


def _fmt(value: float | None, digits: int) -> str:
    return "n/a" if value is None else f"{value:.{digits}f}"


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
        # A run that failed or is not supported has no meaningful time or memory use.
        measured = [
            r for r in items if bool(r.get("supported", True)) and bool(r.get("passed", False))
        ]
        durations = sorted(
            parsed
            for r in measured
            if (
                parsed := _parse_non_negative_finite(
                    r.get("total_ms", r.get("wall_ms"))
                )
            )
            is not None
        )
        all_mem_vals = sorted(
            parsed
            for r in items
            if (
                parsed := _parse_non_negative_finite(
                    r.get("mib_seconds", r.get("integrated_mib_s"))
                )
            )
            is not None
        )
        total_mem = sum(all_mem_vals)
        mem_vals = sorted(
            parsed
            for r in measured
            if (
                parsed := _parse_non_negative_finite(
                    r.get("mib_seconds", r.get("integrated_mib_s"))
                )
            )
            is not None
        )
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
        mean_ms = sum(durations) / len(durations) if durations else None
        ci_lo, ci_hi = bootstrap_ci95(durations) if durations else (None, None)
        passed_mem_vals = [
            parsed
            for r in items
            if bool(r.get("passed", False))
            and (
                parsed := _parse_non_negative_finite(
                    r.get("mib_seconds", r.get("integrated_mib_s"))
                )
            )
            is not None
        ]
        all_passed_have_mem = len(passed_mem_vals) == pass_count and all(
            m > 0.0 for m in passed_mem_vals
        )
        tasks_per_gib_h = (
            pass_count / (total_mem / MIB_SECONDS_PER_GIB_HOUR)
            if total_mem > 0.0 and all_passed_have_mem
            else None
        )
        row: dict[str, Any] = {
            "baseline": baseline,
            "fixture": fixture,
            "n": n,
            "valid_duration_n": len(durations),
            "excluded_duration_n": len(items) - len(durations),
            "pass_count": pass_count,
            "unsupported_count": unsupported_count,
            "overall_pass_rate": overall_pass_rate,
            "supported_pass_rate": supported_pass_rate,
            "pass_rate": overall_pass_rate,
            "mean_ms": _round(mean_ms, 3),
            "median_ms": _round(percentile_sorted(durations, 0.5) if durations else None, 3),
            "p95_ms": _round(percentile_sorted(durations, 0.95) if durations else None, 3),
            "ci95_low_ms": _round(ci_lo, 3),
            "ci95_high_ms": _round(ci_hi, 3),
            "median_integrated_mib_s": _round(percentile_sorted(mem_vals, 0.5) if mem_vals else None, 4),
            "tasks_per_gib_hour": (
                round(tasks_per_gib_h, 2) if tasks_per_gib_h is not None else None
            ),
            "oom_count": oom_count,
        }
        inst_vals = sorted(
            parsed
            for r in items
            if (parsed := _parse_non_negative_finite(r.get("instructions_u"))) is not None
        )
        if inst_vals:
            row["median_instructions_u"] = round(percentile_sorted(inst_vals, 0.5), 1)
        rss_vals = sorted(
            parsed
            for r in items
            if (parsed := _parse_non_negative_finite(r.get("peak_rss_mib"))) is not None
        )
        if rss_vals:
            row["median_peak_rss_mib"] = round(percentile_sorted(rss_vals, 0.5), 2)
        in_tok_vals = [
            parsed
            for r in items
            if (parsed := _parse_non_negative_finite(r.get("input_tokens"))) is not None
        ]
        if in_tok_vals:
            row["mean_input_tokens"] = round(sum(in_tok_vals) / len(in_tok_vals), 2)
        out_tok_vals = [
            parsed
            for r in items
            if (parsed := _parse_non_negative_finite(r.get("output_tokens"))) is not None
        ]
        if out_tok_vals:
            row["mean_output_tokens"] = round(sum(out_tok_vals) / len(out_tok_vals), 2)
        fail_counts: dict[str, int] = defaultdict(int)
        for r in items:
            cat = r.get("failure_category")
            if cat is not None:
                cat_str = str(cat).strip()
                if cat_str:
                    fail_counts[cat_str] += 1
        if fail_counts:
            row["failure_categories"] = dict(sorted(fail_counts.items()))
        rows.append(row)
    return rows


def render_markdown(rows: list[dict[str, Any]]) -> str:
    has_inst = any("median_instructions_u" in r for r in rows)
    has_rss = any("median_peak_rss_mib" in r for r in rows)
    has_tokens = any(
        "mean_input_tokens" in r or "mean_output_tokens" in r for r in rows
    )
    has_failures = any("failure_categories" in r for r in rows)

    headers = [
        "Baseline",
        "Fixture",
        "n",
        "Unsupported",
        "Overall Pass",
        "Supported Pass",
        "Median ms",
        "p95 ms",
        "95% CI ms",
        "Median MiB*s",
        "Tasks/GiB-h",
        "OOM",
    ]
    aligns = [
        "---",
        "---",
        "---:",
        "---:",
        "---:",
        "---:",
        "---:",
        "---:",
        "---",
        "---:",
        "---:",
        "---:",
    ]
    if has_inst:
        headers.append("Median Inst (u)")
        aligns.append("---:")
    if has_rss:
        headers.append("Median Peak RSS MiB")
        aligns.append("---:")
    if has_tokens:
        headers.append("Mean Tokens (in/out)")
        aligns.append("---:")
    if has_failures:
        headers.append("Failures")
        aligns.append("---")

    lines = [
        "# Browser Benchmark Summary",
        "",
        "| " + " | ".join(headers) + " |",
        "| " + " | ".join(aligns) + " |",
    ]
    for r in rows:
        tpg = f"{r['tasks_per_gib_hour']:.2f}" if r["tasks_per_gib_hour"] is not None else "n/a"
        spr = (
            f"{r['supported_pass_rate']:.2%}"
            if r["supported_pass_rate"] is not None
            else "n/a"
        )
        cells = [
            _md_cell(r["baseline"]),
            _md_cell(r["fixture"]),
            str(r["n"]),
            str(r["unsupported_count"]),
            f"{r['overall_pass_rate']:.2%}",
            spr,
            _fmt(r['median_ms'], 3),
            _fmt(r['p95_ms'], 3),
            f"[{_fmt(r['ci95_low_ms'], 3)}, {_fmt(r['ci95_high_ms'], 3)}]",
            _fmt(r['median_integrated_mib_s'], 4),
            tpg,
            str(r["oom_count"]),
        ]
        if has_inst:
            val = r.get("median_instructions_u")
            cells.append(f"{val:.1f}" if val is not None else "n/a")
        if has_rss:
            val = r.get("median_peak_rss_mib")
            cells.append(f"{val:.2f}" if val is not None else "n/a")
        if has_tokens:
            in_t = r.get("mean_input_tokens")
            out_t = r.get("mean_output_tokens")
            in_s = f"{in_t:.2f}" if in_t is not None else "n/a"
            out_s = f"{out_t:.2f}" if out_t is not None else "n/a"
            cells.append(f"{in_s}/{out_s}")
        if has_failures:
            fc = r.get("failure_categories") or {}
            cells.append(
                ", ".join(f"{_md_cell(k)}:{v}" for k, v in fc.items()) if fc else "none"
            )
        lines.append("| " + " | ".join(cells) + " |")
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
