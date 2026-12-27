#!/usr/bin/env python3
"""Generate OSWorld 2.1 benchmark markdown report from recorded JSON results."""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path
from typing import Any

DEFAULT_RESULTS_DIR = Path("/data/Projects/axp-bench/results")
DEFAULT_MATCHED = "osworld-5domain-matched.json"
DEFAULT_RETEST = "p1a-docx-retest.json"
DEFAULT_OUTPUT = Path("/data/Projects/axp-bench/BENCHMARK_REPORT.md")

ABLATION_MODES = [
    "visual-cu",
    "axp-cu-streaming",
    "axp-cu-structured",
    "axp-cu-hybrid",
]


def resolve_path(raw: str, base_dir: Path) -> Path:
    p = Path(raw)
    return p if p.is_absolute() else base_dir / p


def load_records(path: Path) -> list[dict[str, Any]]:
    with path.open(encoding="utf-8") as f:
        text = f.read().strip()
    if not text:
        return []
    raw = json.loads(text)
    if not isinstance(raw, list):
        return []
    deduped: dict[tuple[str, str, str, int], dict[str, Any]] = {}
    for rec in raw:
        if not isinstance(rec, dict):
            continue
        score = rec.get("score")
        if score is None or isinstance(score, bool):
            continue
        try:
            score_f = float(score)
        except (TypeError, ValueError):
            continue
        if math.isnan(score_f):
            continue
        if not rec.get("mode") or not rec.get("domain") or not rec.get("task_id"):
            continue
        rec.setdefault("repeat", 1)
        key = (str(rec["mode"]), str(rec["domain"]), str(rec["task_id"]), int(rec["repeat"]))
        deduped[key] = rec
    return list(deduped.values())


def fmt_mean_std(vals: list[float], fmt: str = ".2f", suffix: str = "") -> str:
    n = len(vals)
    if n == 0:
        return "—"
    if n == 1:
        return f"{vals[0]:{fmt}}{suffix}"
    m = sum(vals) / n
    s = math.sqrt(sum((x - m) ** 2 for x in vals) / (n - 1))
    return f"{m:{fmt}} ± {s:{fmt}}{suffix}"


def fmt_bytes(num_bytes: float) -> str:
    if num_bytes >= 1_000_000:
        return f"{num_bytes / 1_000_000:.2f} MB"
    if num_bytes >= 1_000:
        return f"{num_bytes / 1_000:.1f} KB"
    return f"{num_bytes:.0f} B"


def fmt_ratio(a: float, b: float) -> str:
    if b <= 0:
        return "N/A"
    return f"{a / b:.2f}x"


def finished(rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The runs that did not crash. Only these have meaningful times and sizes."""
    return [r for r in rows if not r.get("error")]


def summarize_mode(rows: list[dict[str, Any]]) -> dict[str, float | int]:
    # A crashed run counts as not passed, but it has no meaningful times.
    total = len(rows)
    passed = sum(1 for r in rows if float(r["score"]) >= 1.0)
    avg_score = sum(float(r["score"]) for r in rows) / total
    rows = finished(rows)
    n = len(rows) or 1
    mean_agent_s = sum(float(r.get("agent_s", 0.0)) for r in rows) / n
    mean_wall_s = sum(float(r.get("wall_s", 0.0)) for r in rows) / n
    mean_steps = sum(int(r.get("steps", 0)) for r in rows) / n
    mean_prompt_toks = sum(int(r.get("prompt_tokens", 0)) for r in rows) / n
    mean_cached_toks = sum(int(r.get("cached_tokens", 0)) for r in rows) / n
    mean_output_toks = sum(int(r.get("output_tokens", 0)) for r in rows) / n
    mean_toks = sum(
        int(r.get("tokens", 0)) or (int(r.get("prompt_tokens", 0)) + int(r.get("output_tokens", 0)))
        for r in rows
    ) / n
    mean_bytes = sum(int(r.get("axp_wire_bytes", r.get("wire_bytes", 0))) for r in rows) / n
    return {
        "n": total,
        "passed": passed,
        "avg_score": avg_score,
        "agent_s": mean_agent_s,
        "wall_s": mean_wall_s,
        "steps": mean_steps,
        "tokens": mean_toks,
        "prompt_tokens": mean_prompt_toks,
        "cached_tokens": mean_cached_toks,
        "output_tokens": mean_output_toks,
        "wire_bytes": mean_bytes,
    }


def render_matched_section(
    matched_records: list[dict[str, Any]],
    matched_path: Path,
    retest_records: list[dict[str, Any]],
    retest_path: Path | None,
) -> list[str]:
    lines: list[str] = []

    ordered_tasks: list[tuple[str, str]] = []
    seen_tasks: set[tuple[str, str]] = set()
    for r in matched_records:
        key = (str(r["domain"]), str(r["task_id"]))
        if key not in seen_tasks:
            seen_tasks.add(key)
            ordered_tasks.append(key)

    by_key: dict[tuple[str, str, str], list[dict[str, Any]]] = {}
    for r in matched_records:
        by_key.setdefault((str(r["mode"]), str(r["domain"]), str(r["task_id"])), []).append(r)

    visual_rows = [
        r
        for dom, tid in ordered_tasks
        for r in by_key.get(("visual-cu", dom, tid), [])
    ]
    hybrid_rows = [
        r
        for dom, tid in ordered_tasks
        for r in by_key.get(("axp-cu-hybrid", dom, tid), [])
    ]

    # Build overlay if retest records exist
    retest_map: dict[tuple[str, str, str], dict[str, Any]] = {}
    for rec in retest_records:
        key = (str(rec["mode"]), str(rec["domain"]), str(rec["task_id"]))
        retest_map[key] = rec

    overlay_rows: list[dict[str, Any]] = []
    overlaid_tasks: list[tuple[str, str]] = []
    for rec in hybrid_rows:
        key = (str(rec["mode"]), str(rec["domain"]), str(rec["task_id"]))
        if key in retest_map:
            overlay_rows.append(retest_map[key])
            overlaid_tasks.append((str(rec["domain"]), str(rec["task_id"])))
        else:
            overlay_rows.append(rec)

    task_count = len(ordered_tasks)
    lines.append(f"## 1. {task_count}-Task Matched OSWorld 2.1 Summary")
    lines.append("")
    lines.append(f"Source: `{matched_path.name}`" + (f" + `{retest_path.name}`" if retest_path and overlaid_tasks else ""))
    lines.append("")
    lines.append(
        "| Mode | Pass Rate | Avg Score | Mean Agent (s) | Mean Wall (s) | Steps/Task | Tokens/Task | Wire Bytes/Task |"
    )
    lines.append(
        "| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |"
    )

    v_stats = summarize_mode(visual_rows) if visual_rows else None
    h_stats = summarize_mode(hybrid_rows) if hybrid_rows else None
    o_stats = summarize_mode(overlay_rows) if (overlay_rows and overlaid_tasks) else None

    def _row(label: str, stats: dict[str, float | int]) -> str:
        n = int(stats["n"])
        passed = int(stats["passed"])
        pct = (100.0 * passed / n) if n else 0.0
        tok_str = f"{stats['tokens']:,.0f}"
        if float(stats.get("cached_tokens", 0)) > 0 or float(stats.get("prompt_tokens", 0)) > 0:
            tok_str += f" ({stats['prompt_tokens']:,.0f}p/{stats['cached_tokens']:,.0f}c/{stats['output_tokens']:,.0f}o)"
        return (
            f"| {label} | {passed}/{n} ({pct:.0f}%) | {stats['avg_score']:.3f} | "
            f"{stats['agent_s']:.2f} | {stats['wall_s']:.2f} | {stats['steps']:.1f} | "
            f"{tok_str} | {fmt_bytes(float(stats['wire_bytes']))} |"
        )

    if v_stats:
        lines.append(_row("`visual-cu`", v_stats))
    if h_stats:
        lines.append(_row("`axp-cu-hybrid` (raw matched)", h_stats))
    if o_stats:
        lines.append(_row("`axp-cu-hybrid` (`v0.2.0` `.docx` overlay)[^1]", o_stats))

    lines.append("")
    def _run_key(rec: dict[str, Any]) -> tuple[str, str, int]:
        return (str(rec["domain"]), str(rec["task_id"]), int(rec["repeat"]))

    # Compare times only over the runs that both modes finished.
    paired = {_run_key(r) for r in finished(visual_rows)} & {
        _run_key(r) for r in finished(hybrid_rows)
    }
    if paired:
        v_stats = summarize_mode([r for r in visual_rows if _run_key(r) in paired])
        h_stats = summarize_mode([r for r in hybrid_rows if _run_key(r) in paired])
        agent_speedup = fmt_ratio(float(v_stats["agent_s"]), float(h_stats["agent_s"]))
        wire_ratio = fmt_ratio(float(v_stats["wire_bytes"]), float(h_stats["wire_bytes"]))
        lines.append(
            f"- **Raw matched comparison (`visual-cu` vs `axp-cu-hybrid`)**: "
            f"{agent_speedup} faster mean agent time, {wire_ratio} lower mean wire bytes."
        )
    if overlaid_tasks and retest_path is not None:
        task_list = ", ".join(f"`{dom}/{tid}`" for dom, tid in overlaid_tasks)
        lines.append(
            f"[^1]: Overlays {len(overlaid_tasks)} retested `.docx` task(s) from `{retest_path.name}` "
            f"({task_list}) onto the raw matched run."
        )
    lines.append("")

    # Per-task table
    lines.append("### Per-Task Breakdown")
    lines.append("")
    lines.append(
        "| Domain | Task ID | `visual-cu` Score | `visual-cu` Agent (s) | `visual-cu` Bytes | "
        "`axp-cu-hybrid` Score | `axp-cu-hybrid` Agent (s) | `axp-cu-hybrid` Bytes |"
    )
    lines.append(
        "| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |"
    )

    def _fmt_bytes_agg(recs: list[dict[str, Any]]) -> str:
        vals = [float(r.get("axp_wire_bytes", r.get("wire_bytes", 0))) for r in finished(recs)]
        if not vals:
            return "—"
        if len(vals) == 1:
            return fmt_bytes(vals[0])
        m = sum(vals) / len(vals)
        s = math.sqrt(sum((x - m) ** 2 for x in vals) / (len(vals) - 1))
        return f"{fmt_bytes(m)} ± {fmt_bytes(s)}"

    def _fmt_score_agg(recs: list[dict[str, Any]]) -> str:
        scores = [float(r["score"]) for r in recs]
        if len(scores) == 1:
            return f"{scores[0]:.2f}"
        passed = sum(1 for sc in scores if sc >= 1.0)
        return f"{passed}/{len(scores)} ({fmt_mean_std(scores)})"

    for dom, tid in ordered_tasks:
        v_list = by_key.get(("visual-cu", dom, tid), [])
        h_list = by_key.get(("axp-cu-hybrid", dom, tid), [])
        o = retest_map.get(("axp-cu-hybrid", dom, tid))

        v_score = _fmt_score_agg(v_list) if v_list else "N/A"
        v_agent = fmt_mean_std([float(r.get("agent_s", 0.0)) for r in finished(v_list)]) if v_list else "N/A"
        v_bytes = _fmt_bytes_agg(v_list) if v_list else "N/A"

        if h_list and o:
            h_score = f"{_fmt_score_agg(h_list)} -> {float(o['score']):.2f}[^1]"
            h_agent = f"{fmt_mean_std([float(r.get('agent_s', 0.0)) for r in finished(h_list)])} ({float(o.get('agent_s', 0.0)):.2f})"
            h_bytes = (
                f"{_fmt_bytes_agg(h_list)} "
                f"({fmt_bytes(float(o.get('axp_wire_bytes', o.get('wire_bytes', 0))))})"
            )
        elif h_list:
            h_score = _fmt_score_agg(h_list)
            h_agent = fmt_mean_std([float(r.get("agent_s", 0.0)) for r in finished(h_list)])
            h_bytes = _fmt_bytes_agg(h_list)
        else:
            h_score = h_agent = h_bytes = "N/A"

        lines.append(
            f"| `{dom}` | `{tid[:8]}` | {v_score} | {v_agent} | {v_bytes} | "
            f"{h_score} | {h_agent} | {h_bytes} |"
        )
    lines.append("")
    return lines


def render_ablation_section(
    ablation_records: list[dict[str, Any]],
    ablation_path: Path | None,
) -> list[str]:
    lines: list[str] = []
    unique_tasks: list[tuple[str, str]] = []
    seen_tasks: set[tuple[str, str]] = set()
    max_rep = 1
    for rec in ablation_records:
        tkey = (str(rec["domain"]), str(rec["task_id"]))
        if tkey not in seen_tasks:
            seen_tasks.add(tkey)
            unique_tasks.append(tkey)
        rep = int(rec.get("repeat", 1))
        if rep > max_rep:
            max_rep = rep

    num_tasks = len(unique_tasks)
    total_runs = len(ablation_records)
    if num_tasks == 1:
        dom, tid = unique_tasks[0]
        lines.append(f"## 2. 4-Way Controlled Ablation on `{dom}/{tid[:8]}` ({total_runs} runs)")
    elif num_tasks > 1:
        lines.append(f"## 2. {num_tasks}-Domain 4-Way Controlled Ablation ({total_runs} runs, {max_rep} repeats)")
    else:
        lines.append("## 2. 4-Way Controlled Ablation on `os/13584542`")
    lines.append("")
    if ablation_path is not None and ablation_path.exists():
        lines.append(f"Source: `{ablation_path.name}`")
    else:
        lines.append("Source: *(not yet recorded)*")
    lines.append("")
    lines.append(
        "| Mode | Pass (k/N) | Avg Score | Agent (s) | Wall (s) | Obs (ms) | LLM (ms) | Exec (ms) | Steps | 304 Hits | Tokens | AXP Wire | Model Payload |"
    )
    lines.append(
        "| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |"
    )

    def _fmt_bytes_list(vals: list[float]) -> str:
        if not vals:
            return "—"
        if len(vals) == 1:
            return fmt_bytes(vals[0])
        m = sum(vals) / len(vals)
        s = math.sqrt(sum((x - m) ** 2 for x in vals) / (len(vals) - 1))
        return f"{fmt_bytes(m)} ± {fmt_bytes(s)}"

    by_mode: dict[str, list[dict[str, Any]]] = {}
    for rec in ablation_records:
        by_mode.setdefault(str(rec["mode"]), []).append(rec)

    for mode in ABLATION_MODES:
        rows = by_mode.get(mode)
        if not rows:
            lines.append(
                f"| `{mode}` | N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | "
                f"N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | "
                f"N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | — |"
            )
            continue
        n = len(rows)
        scores = [float(r["score"]) for r in rows]
        passed = sum(1 for sc in scores if sc >= 1.0)
        pct = (100.0 * passed / n) if n else 0.0
        pass_str = f"{passed}/{n} ({pct:.0f}%)"
        rows = finished(rows)
        n = len(rows) or 1
        agent_s = fmt_mean_std([float(r.get("agent_s", 0.0)) for r in rows], ".2f")
        wall_s = fmt_mean_std([float(r.get("wall_s", 0.0)) for r in rows], ".2f")
        obs_ms = fmt_mean_std([float(r.get("obs_ms", 0.0)) for r in rows], ".0f")
        llm_ms = fmt_mean_std([float(r.get("llm_ms", 0.0)) for r in rows], ".0f")
        exec_ms = fmt_mean_std([float(r.get("exec_ms", 0.0)) for r in rows], ".0f")
        steps = fmt_mean_std([float(r.get("steps", 0)) for r in rows], ".1f")
        hits_304 = fmt_mean_std([float(r.get("screen_304_hits", 0)) for r in rows], ".1f")
        toks = fmt_mean_std(
            [
                float(int(r.get("tokens", 0)) or (int(r.get("prompt_tokens", 0)) + int(r.get("output_tokens", 0))))
                for r in rows
            ],
            ",.0f",
        )
        if any(r.get("cached_tokens") is not None for r in rows):
            p_mean = sum(int(r.get("prompt_tokens", 0)) for r in rows) / n
            c_mean = sum(int(r.get("cached_tokens", 0)) for r in rows) / n
            o_mean = sum(int(r.get("output_tokens", 0)) for r in rows) / n
            toks += f" ({p_mean:,.0f}p/{c_mean:,.0f}c/{o_mean:,.0f}o)"
        wbytes = _fmt_bytes_list([float(r.get("axp_wire_bytes", r.get("wire_bytes", 0))) for r in rows])
        mp_vals = [float(r["model_payload_bytes"]) for r in rows if r.get("model_payload_bytes") is not None]
        mp_str = _fmt_bytes_list(mp_vals)
        lines.append(
            f"| `{mode}` | {pass_str} | {fmt_mean_std(scores, '.2f')} | {agent_s} | {wall_s} | "
            f"{obs_ms} | {llm_ms} | {exec_ms} | "
            f"{steps} | {hits_304} | {toks} | {wbytes} | {mp_str} |"
        )
    lines.append("")

    if num_tasks > 1 or max_rep > 1:
        lines.append("### Per-Task Ablation Breakdown")
        lines.append("")
        lines.append(
            "| Domain | Task | Mode | Pass (k/N) | Agent (s) | Obs (ms) | LLM (ms) | Exec (ms) | Steps | 304 Hits | AXP Wire | Model Payload |"
        )
        lines.append(
            "| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |"
        )
        by_task_mode: dict[tuple[str, str, str], list[dict[str, Any]]] = {}
        for rec in ablation_records:
            by_task_mode.setdefault(
                (str(rec["domain"]), str(rec["task_id"]), str(rec["mode"])), []
            ).append(rec)
        for dom, tid in unique_tasks:
            for mode in ABLATION_MODES:
                rows = by_task_mode.get((dom, tid, mode))
                if not rows:
                    continue
                n = len(rows)
                scores = [float(r["score"]) for r in rows]
                passed = sum(1 for sc in scores if sc >= 1.0)
                pct = (100.0 * passed / n) if n else 0.0
                pass_str = f"{passed}/{n} ({pct:.0f}%)"
                rows = finished(rows)
                n = len(rows) or 1
                agent_s = fmt_mean_std([float(r.get("agent_s", 0.0)) for r in rows], ".2f")
                obs_ms = fmt_mean_std([float(r.get("obs_ms", 0.0)) for r in rows], ".0f")
                llm_ms = fmt_mean_std([float(r.get("llm_ms", 0.0)) for r in rows], ".0f")
                exec_ms = fmt_mean_std([float(r.get("exec_ms", 0.0)) for r in rows], ".0f")
                steps = fmt_mean_std([float(r.get("steps", 0)) for r in rows], ".1f")
                hits_304 = fmt_mean_std([float(r.get("screen_304_hits", 0)) for r in rows], ".1f")
                wbytes = _fmt_bytes_list([float(r.get("axp_wire_bytes", r.get("wire_bytes", 0))) for r in rows])
                mp_vals = [float(r["model_payload_bytes"]) for r in rows if r.get("model_payload_bytes") is not None]
                mp_str = _fmt_bytes_list(mp_vals)
                lines.append(
                    f"| `{dom}` | `{tid[:8]}` | `{mode}` | {pass_str} | {agent_s} | "
                    f"{obs_ms} | {llm_ms} | {exec_ms} | {steps} | {hits_304} | {wbytes} | {mp_str} |"
                )
        lines.append("")

    return lines


def render_reproducibility_section(
    matched_name: str,
    retest_name: str | None,
    ablation_name: str | None,
    output_path: Path,
    ablation_records: list[dict[str, Any]] | None = None,
) -> list[str]:
    unique_ablation_tasks = sorted(
        {(str(r["domain"]), str(r["task_id"])) for r in (ablation_records or [])}
    )
    max_ablation_rep = max((int(r.get("repeat", 1)) for r in (ablation_records or [])), default=1)
    lines: list[str] = []
    lines.append("## 3. Reproducibility Commands & Methodological Caveats")
    lines.append("")
    lines.append("### Reproducibility Commands")
    lines.append("")
    lines.append("```bash")
    lines.append("# 10-task matched OSWorld 2.1 run (visual-cu vs axp-cu-hybrid)")
    lines.append(
        "python3 osworld/run_real_osworld.py --mode matched --tasks 10 --max-steps 10 "
        f"--output results/{matched_name} --resume"
    )
    lines.append("")
    lines.append("# v0.2.0 .docx retest on libreoffice_writer/0a0faba3")
    lines.append(
        "python3 osworld/run_real_osworld.py --mode axp-cu-hybrid "
        "--task-id libreoffice_writer/0a0faba3 --max-steps 10 "
        f"--output results/{retest_name or DEFAULT_RETEST}"
    )
    lines.append("")
    if len(unique_ablation_tasks) > 1:
        lines.append(
            f"# {len(unique_ablation_tasks)}-domain 4-way controlled ablation ({max_ablation_rep} repeats)"
        )
        lines.append(
            f"python3 osworld/run_real_osworld.py --mode all --tasks {len(unique_ablation_tasks)} "
            f"--repeats {max_ablation_rep} --max-steps 15 "
            f"--output results/{ablation_name or 'v031-5domain-ablation-r2.json'} --resume"
        )
    else:
        lines.append("# 4-way controlled ablation on os/13584542")
        lines.append(
            "python3 osworld/run_real_osworld.py --mode all "
            "--task-id os/13584542 --max-steps 10 "
            f"--output results/{ablation_name or 'p1c-ablation-13584542.json'} --resume"
        )
    lines.append("")
    lines.append("# Regenerate this report")
    cmd = f"python3 osworld/generate_report.py --matched {matched_name}"
    if retest_name:
        cmd += f" --retest {retest_name}"
    if ablation_name:
        cmd += f" --ablation {ablation_name}"
    cmd += f" --output {output_path}"
    lines.append(cmd)
    lines.append("```")
    lines.append("")
    lines.append("### Methodological Caveats")
    lines.append("")
    lines.append(
        "- **Agent time vs. wall time**: `Agent (s)` sums `obs_ms + llm_ms + exec_ms + other_ms` "
        "and excludes OSWorld VM `reset_ms` and `eval_ms` overhead, which depend on container/QEMU startup."
    )
    lines.append(
        "- **Overlay disclosure**: The `v0.2.0` `.docx` overlay replaces only the retested `.docx` task(s) "
        "onto the raw matched run; both raw matched and overlaid pass rates are reported side by side."
    )
    lines.append(
        "- **Live LLM & VM variance**: All runs execute against live Gemini API endpoints and live Ubuntu 22.04 "
        "OSWorld VMs; latency and step counts vary across runs (reported as `mean ± sample stdev` when `N > 1`)."
    )
    if len(unique_ablation_tasks) > 1:
        lines.append(
            f"- **Controlled ablation scope**: The {len(unique_ablation_tasks)}-domain 4-way ablation "
            f"({max_ablation_rep} repeats per task/mode) isolates protocol, media caching, structured a11y, and "
            "hybrid semantic+plugin execution on identical upstream OSWorld 2.1 tasks and unmodified evaluators. "
            "`AXP Wire` measures host-to-client traffic; `Model Payload` measures client-to-LLM payload bytes. "
            "`304 Hits` counts HTTP `304 Not Modified` responses from AXP's `/media/screen.jpg` `If-None-Match` cache."
        )
    else:
        lines.append(
            "- **Controlled ablation scope**: The 4-way ablation on `os/13584542` isolates protocol and observation "
            "overhead (`visual-cu`, `axp-cu-streaming`, `axp-cu-structured`, `axp-cu-hybrid`) on a single task "
            "rather than measuring full-suite accuracy. `304 Hits` counts HTTP `304 Not Modified` responses from "
            "AXP's `/media/screen.jpg` `If-None-Match` cache (`visual-cu` does not use this endpoint)."
        )
    lines.append("")
    return lines


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Generate OSWorld 2.1 benchmark report from JSON result files"
    )
    parser.add_argument(
        "--results-dir",
        type=Path,
        default=DEFAULT_RESULTS_DIR,
        help=f"Directory containing result JSON files (default: {DEFAULT_RESULTS_DIR})",
    )
    parser.add_argument(
        "--matched",
        default=DEFAULT_MATCHED,
        help=f"Matched benchmark JSON filename or path (default: {DEFAULT_MATCHED})",
    )
    parser.add_argument(
        "--retest",
        default=None,
        help=f"Optional retest overlay JSON filename or path (default: {DEFAULT_RETEST} if present)",
    )
    parser.add_argument(
        "--ablation",
        default=None,
        help="Optional 4-way ablation JSON filename or path (e.g. p1c-ablation-13584542.json)",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=DEFAULT_OUTPUT,
        help=f"Output markdown report path (default: {DEFAULT_OUTPUT})",
    )
    args = parser.parse_args()

    results_dir: Path = args.results_dir
    matched_path = resolve_path(args.matched, results_dir)
    if not matched_path.exists():
        print(f"Error: matched results file not found: {matched_path}", file=sys.stderr)
        return 1
    matched_records = load_records(matched_path)

    retest_path: Path | None = None
    retest_records: list[dict[str, Any]] = []
    if args.retest is not None and args.retest.strip().lower() not in ("", "none"):
        retest_path = resolve_path(args.retest, results_dir)
        if not retest_path.exists():
            print(f"Error: retest file not found: {retest_path}", file=sys.stderr)
            return 1
        retest_records = load_records(retest_path)
    elif args.retest is None:
        candidate = results_dir / DEFAULT_RETEST
        if candidate.exists():
            retest_path = candidate
            retest_records = load_records(candidate)

    ablation_path: Path | None = None
    ablation_records: list[dict[str, Any]] = []
    if args.ablation is not None:
        ablation_path = resolve_path(args.ablation, results_dir)
        if ablation_path.exists():
            ablation_records = load_records(ablation_path)

    report_lines: list[str] = [
        "# OSWorld 2.1 Benchmark Report",
        "",
    ]
    report_lines.extend(
        render_matched_section(matched_records, matched_path, retest_records, retest_path)
    )
    report_lines.extend(render_ablation_section(ablation_records, ablation_path))
    report_lines.extend(
        render_reproducibility_section(
            matched_name=matched_path.name,
            retest_name=retest_path.name if retest_path else None,
            ablation_name=ablation_path.name if ablation_path else None,
            output_path=args.output,
            ablation_records=ablation_records,
        )
    )

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("\n".join(report_lines), encoding="utf-8")
    print(f"Wrote benchmark report to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
