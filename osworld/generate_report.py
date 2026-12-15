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
    out: list[dict[str, Any]] = []
    for rec in raw:
        if not isinstance(rec, dict) or rec.get("error"):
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
        out.append(rec)
    return out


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


def summarize_mode(rows: list[dict[str, Any]]) -> dict[str, float | int]:
    n = len(rows)
    passed = sum(1 for r in rows if float(r["score"]) >= 1.0)
    avg_score = sum(float(r["score"]) for r in rows) / n
    mean_agent_s = sum(float(r.get("agent_s", 0.0)) for r in rows) / n
    mean_wall_s = sum(float(r.get("wall_s", 0.0)) for r in rows) / n
    mean_steps = sum(int(r.get("steps", 0)) for r in rows) / n
    mean_toks = sum(
        int(r.get("prompt_tokens", 0)) + int(r.get("output_tokens", 0))
        for r in rows
    ) / n
    mean_bytes = sum(int(r.get("axp_wire_bytes", r.get("wire_bytes", 0))) for r in rows) / n
    return {
        "n": n,
        "passed": passed,
        "avg_score": avg_score,
        "agent_s": mean_agent_s,
        "wall_s": mean_wall_s,
        "steps": mean_steps,
        "tokens": mean_toks,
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

    by_key: dict[tuple[str, str, str], dict[str, Any]] = {
        (str(r["mode"]), str(r["domain"]), str(r["task_id"])): r
        for r in matched_records
    }

    visual_rows = [
        by_key[("visual-cu", dom, tid)]
        for dom, tid in ordered_tasks
        if ("visual-cu", dom, tid) in by_key
    ]
    hybrid_rows = [
        by_key[("axp-cu-hybrid", dom, tid)]
        for dom, tid in ordered_tasks
        if ("axp-cu-hybrid", dom, tid) in by_key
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
        return (
            f"| {label} | {passed}/{n} ({pct:.0f}%) | {stats['avg_score']:.3f} | "
            f"{stats['agent_s']:.2f} | {stats['wall_s']:.2f} | {stats['steps']:.1f} | "
            f"{stats['tokens']:,.0f} | {fmt_bytes(float(stats['wire_bytes']))} |"
        )

    if v_stats:
        lines.append(_row("`visual-cu`", v_stats))
    if h_stats:
        lines.append(_row("`axp-cu-hybrid` (raw matched)", h_stats))
    if o_stats:
        lines.append(_row("`axp-cu-hybrid` (`v0.2.0` `.docx` overlay)[^1]", o_stats))

    lines.append("")
    if v_stats and h_stats:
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

    for dom, tid in ordered_tasks:
        v = by_key.get(("visual-cu", dom, tid))
        h = by_key.get(("axp-cu-hybrid", dom, tid))
        o = retest_map.get(("axp-cu-hybrid", dom, tid))

        v_score = f"{float(v['score']):.2f}" if v else "N/A"
        v_agent = f"{float(v.get('agent_s', 0.0)):.2f}" if v else "N/A"
        v_bytes = fmt_bytes(float(v.get("axp_wire_bytes", v.get("wire_bytes", 0)))) if v else "N/A"

        if h and o:
            h_score = f"{float(h['score']):.2f} -> {float(o['score']):.2f}[^1]"
            h_agent = f"{float(h.get('agent_s', 0.0)):.2f} ({float(o.get('agent_s', 0.0)):.2f})"
            h_bytes = (
                f"{fmt_bytes(float(h.get('axp_wire_bytes', h.get('wire_bytes', 0))))} "
                f"({fmt_bytes(float(o.get('axp_wire_bytes', o.get('wire_bytes', 0))))})"
            )
        elif h:
            h_score = f"{float(h['score']):.2f}"
            h_agent = f"{float(h.get('agent_s', 0.0)):.2f}"
            h_bytes = fmt_bytes(float(h.get("axp_wire_bytes", h.get("wire_bytes", 0))))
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
    lines.append("## 2. 4-Way Controlled Ablation on `os/13584542`")
    lines.append("")
    if ablation_path is not None and ablation_path.exists():
        lines.append(f"Source: `{ablation_path.name}`")
    else:
        lines.append("Source: *(not yet recorded)*")
    lines.append("")
    lines.append(
        "| Mode | Score | Agent (s) | Wall (s) | Obs (ms) | LLM (ms) | Exec (ms) | Steps | 304 Hits | Tokens | AXP Wire | Model Payload |"
    )
    lines.append(
        "| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |"
    )

    by_mode: dict[str, list[dict[str, Any]]] = {}
    for rec in ablation_records:
        by_mode.setdefault(str(rec["mode"]), []).append(rec)

    for mode in ABLATION_MODES:
        rows = by_mode.get(mode)
        if not rows:
            lines.append(
                f"| `{mode}` | N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | "
                f"N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | "
                f"N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | N/A (not recorded) | — |"
            )
            continue
        n = len(rows)
        score = sum(float(r["score"]) for r in rows) / n
        agent_s = sum(float(r.get("agent_s", 0.0)) for r in rows) / n
        wall_s = sum(float(r.get("wall_s", 0.0)) for r in rows) / n
        obs_ms = sum(float(r.get("obs_ms", 0.0)) for r in rows) / n
        llm_ms = sum(float(r.get("llm_ms", 0.0)) for r in rows) / n
        exec_ms = sum(float(r.get("exec_ms", 0.0)) for r in rows) / n
        steps = sum(int(r.get("steps", 0)) for r in rows) / n
        hits_304 = sum(int(r.get("screen_304_hits", 0)) for r in rows) / n
        toks = sum(
            int(r.get("prompt_tokens", 0)) + int(r.get("output_tokens", 0))
            for r in rows
        ) / n
        wbytes = sum(int(r.get("axp_wire_bytes", r.get("wire_bytes", 0))) for r in rows) / n
        mp_vals = [int(r["model_payload_bytes"]) for r in rows if r.get("model_payload_bytes") is not None]
        mp_str = fmt_bytes(sum(mp_vals) / len(mp_vals)) if mp_vals else "—"
        lines.append(
            f"| `{mode}` | {score:.2f} | {agent_s:.2f} | {wall_s:.2f} | "
            f"{obs_ms:.0f} | {llm_ms:.0f} | {exec_ms:.0f} | "
            f"{steps:.1f} | {hits_304:.1f} | {toks:,.0f} | {fmt_bytes(wbytes)} | {mp_str} |"
        )
    lines.append("")
    return lines


def render_reproducibility_section(
    matched_name: str,
    retest_name: str | None,
    ablation_name: str | None,
    output_path: Path,
) -> list[str]:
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
        "OSWorld VMs; latency and step counts vary across runs."
    )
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
    if args.retest is not None:
        retest_path = resolve_path(args.retest, results_dir)
        if not retest_path.exists():
            print(f"Error: retest file not found: {retest_path}", file=sys.stderr)
            return 1
        retest_records = load_records(retest_path)
    else:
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
        )
    )

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("\n".join(report_lines), encoding="utf-8")
    print(f"Wrote benchmark report to {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
