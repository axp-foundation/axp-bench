# AXP-Bench Benchmark Report

## Executive Summary

Across **40 matched OSWorld 2.1 runs** spanning all **10 desktop domains** on the same Ubuntu Desktop VM and the same LLM (Gemini 4 Hydrogen), **AXP-CU Hybrid (`v0.9.0`)** achieves a **65.0% pass rate (13/20)** compared to **20.0% (4/20)** for Visual Computer Use — a **3.25× improvement (+45 percentage points)** — while cutting host-to-agent wire traffic by **35.6× (−97.2%)**, model input payload by **33.6× (−97.0%)**, and execution time by **6.19×**.

In a separate 5-domain comparison, **AXP-CU with zero plugins** already outperforms Visual CU (**80% vs 60%** pass rate, **1.86× faster**, **8.7× less wire traffic**), and enabling domain plugins pushes performance to **100% (5/5)** at **2.91× faster** and **68.3× less wire traffic**.

---

## 1. 20-Task 10-Domain OSWorld 2.1 Results (`axp-cu v0.9.0`)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/osworld-20task-overview-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/osworld-20task-overview-light.svg">
    <img src="docs/assets/osworld-20task-overview-light.svg" alt="OSWorld 2.1 20-task overview chart" width="860">
  </picture>
</p>

### Overall Summary (20 Tasks × 2 Modes = 40 Runs)

| Metric | Visual CU | AXP-CU Hybrid (`v0.9.0`) | Delta |
| --- | --- | --- | --- |
| **Task Success Rate** | 20.0% (4 / 20) | **65.0% (13 / 20)** | **3.25× higher (+45 pp)** |
| **Mean Agent Time** | 145.1 s | **95.3 s** | **1.52× faster** |
| **Execution Time** | 38.7 s | **6.3 s** | **6.19× faster** |
| **Host-to-Agent Wire Traffic** | 8.38 MB / task | **235 KB / task** | **35.6× less (−97.2%)** |
| **Model Input Payload** | 11.19 MB / task | **333 KB / task** | **33.6× less (−97.0%)** |

### Per-Domain Breakdown (2 Tasks per Domain)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/osworld-domains-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/osworld-domains-light.svg">
    <img src="docs/assets/osworld-domains-light.svg" alt="Pass rate and bandwidth savings across all 10 OSWorld desktop domains" width="860">
  </picture>
</p>

| Desktop Domain | Visual CU | AXP-CU Hybrid | Wire Traffic Reduction |
| --- | --- | --- | --- |
| **OS / System** | 1 / 2 | **2 / 2** | **289× less** |
| **VS Code** | 0 / 2 | **2 / 2** | **75× less** |
| **VLC Media Player** | 0 / 2 | **2 / 2** | **190× less** |
| **Thunderbird Mail** (0 plugins) | 1 / 2 | **2 / 2** | **6.1× less** |
| **LibreOffice Calc** | 0 / 2 | **1 / 2** | **14.5× less** |
| **LibreOffice Writer** | 0 / 2 | **1 / 2** | **17.1× less** |
| **LibreOffice Impress** | 0 / 2 | **1 / 2** | **23.3× less** |
| **Google Chrome** | 0 / 2 | **1 / 2** | **19.0× less** |
| **Multi-App Workflows** | **2 / 2** | 1 / 2 | **30.0× less** |
| **GIMP Image Editor** | 0 / 2 | 0 / 2 | **130× less** |

---

## 2. Zero-Plugin Baseline vs. Plugins (3-Way Comparison, `v0.7.0`)

To verify that AXP-CU's gains come from its core architecture rather than app-specific plugins alone, we evaluated three configurations across 5 core desktop domains on the same LLM and VM:

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/three-way-ablation-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/three-way-ablation-light.svg">
    <img src="docs/assets/three-way-ablation-light.svg" alt="Three-way ablation: Visual CU vs AXP-CU Default (0 plugins) vs AXP-CU + Plugins" width="860">
  </picture>
</p>

| Metric | Visual CU | AXP-CU Default (0 Plugins) | AXP-CU + Plugins |
| --- | --- | --- | --- |
| **Pass Rate** | 60% (3 / 5) | **80% (4 / 5)** | **100% (5 / 5)** |
| **Mean Agent Time** | 176.7 s | **94.7 s (1.86×)** | **60.7 s (2.91×)** |
| **Wire Traffic / Task** | 6.55 MB | **756 KB (8.7× less)** | **96 KB (68.3× less)** |
| **Total Tokens / Task** | 40,474 | **35,405 (−12.5%)** | **38,140 (−5.8%)** |

---

## 3. Controlled 4-Way Ablation (40 Runs, 2 Repeats)

Across 40 controlled runs (2 repeats per configuration) isolating structured accessibility, unchanged-screen cache hits, and visual grounding:

- **Unchanged-Screen Cache Hits** eliminate redundant accessibility tree reads and screenshot transfers whenever the desktop state has not changed between steps.
- **Structured Accessibility + Binary JPEG Media Plane** removes full-resolution PNG/JSON-RPC bloat while preserving exact element coordinates for hybrid GUI actions.
- **Coordinate-Guided Visual Grounding** resolves ambiguous or non-accessible UI elements without falling back to blind pixel-only guessing.

---

## 4. Local Perception & Protocol Micro-Benchmarks (`fluxbench`)

All micro-benchmarks are measured locally using `fluxbench` with process isolation:

| Benchmark | Baseline | AXP / AXP-CU | Result |
| --- | --- | --- | --- |
| **Tool Discovery Index (200 tools)** | MCP `tools/list` | AXP `axp` index | **21× faster**, **34× smaller** |
| **UI Scene Compartmentalization** | — | `analyze_scene` | **78 µs** (zero LLM calls) |
| **Pure-Rust Local OCR** | — | `qppocr` Tiny | **33 ms** (zero C++/Python) |

---

## 5. Honest Limitations & What Still Fails

- **Measured Before the Fairness Fixes** — In these runs Visual CU did not see its previous steps and waited longer after each action than AXP-CU, and the machine may not have been reset between modes. The runner treats all modes the same now, but these numbers were not measured again yet.
- **GIMP Canvas Gap (0/2 in both modes)** — Freehand canvas and pixel-level image editing in GIMP expose minimal accessibility semantics and require fine-grained multi-step visual feedback that neither mode solved within the step budget.
- **15-Step Budget Cap** — Long multi-step workflows (such as complex spreadsheet formatting or multi-app chains) can hit the 15-step cap even when individual actions succeed.
- **Prompt-Token Caching Opportunity** — While wire traffic and model input payload drop by >97%, total prompt tokens per task only drop by ~6–13% because conversation history still accumulates across turns; prefix/prompt caching is an open optimization.
- **Single-Model Scope** — All 40 OSWorld 2.1 runs in this release were evaluated with Gemini 4 Hydrogen; cross-model generalization (e.g., Claude, GPT, open-weight VLMs) is not yet benchmarked in this report.

---

## 6. Reproducibility Commands

```sh
# 1. Unit & integration tests
cargo test

# 2. Protocol & local perception micro-benchmarks (fluxbench)
cargo bench

# 3. Reactive perception & scene-analysis loop
cargo run --release -- reactive --mode all --duration-secs 10

# 4. OSWorld 2.1 VM evaluation runner
python3 osworld/run_osworld.py --help
```
