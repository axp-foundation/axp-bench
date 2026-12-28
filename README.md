<div align="center">

# axp-bench

<h3>Reproducible benchmark suite for AXP protocol efficiency and AXP-CU desktop computer use.</h3>

<p>
  <a href="#headline-results"><strong>Results</strong></a>
  ·
  <a href="#what-this-suite-measures"><strong>Methodology</strong></a>
  ·
  <a href="#quick-start"><strong>Quick Start</strong></a>
  ·
  <a href="BENCHMARK_REPORT.md"><strong>Full Report</strong></a>
  ·
  <a href="https://discord.gg/c5zE47h6gE"><strong>Discord</strong></a>
</p>

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/osworld-20task-overview-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/osworld-20task-overview-light.svg">
    <img src="docs/assets/osworld-20task-overview-light.svg" alt="OSWorld 2.1 20-task overview: AXP-CU Hybrid achieves 65% pass rate vs 20% for Visual CU, 1.52x faster agent time, 6.19x faster execution, and 35.6x less wire traffic." width="820">
  </picture>
</p>

</div>

## Headline Results

> **Note:** The OSWorld and MCP comparisons below were measured before the runner was made fairer. Now every mode sees its previous steps, waits the same time after an action and starts on a fresh machine, and both protocols get the same instructions. These results have to be measured again and may change.

| Benchmark | Baseline | AXP / AXP-CU | Improvement |
| --- | --- | --- | --- |
| **OSWorld 2.1 (20 tasks, 10 domains)** | Visual CU: **20.0%** (4/20) | AXP-CU Hybrid: **65.0%** (13/20) | **3.25× higher** (+45 pp) |
| **Mean Agent Time (20 tasks)** | Visual CU: **145.1 s** | AXP-CU Hybrid: **95.3 s** | **1.52× faster** |
| **Execution Time (20 tasks)** | Visual CU: **38.7 s** | AXP-CU Hybrid: **6.3 s** | **6.19× faster** |
| **Host-to-Agent Wire Traffic** | Visual CU: **8.38 MB/task** | AXP-CU Hybrid: **235 KB/task** | **35.6× less** (−97.2%) |
| **Model Input Payload** | Visual CU: **11.19 MB/task** | AXP-CU Hybrid: **333 KB/task** | **33.6× less** (−97.0%) |
| **Zero-Plugin Baseline (5 core domains)** | Visual CU: **60%** (3/5) | AXP-CU Default (0 plugins): **80%** (4/5) | **1.86× faster**, **8.7× less wire** |
| **Plugin-Accelerated (5 core domains)** | Visual CU: **60%** (3/5) | AXP-CU + Plugins: **100%** (5/5) | **2.91× faster**, **68.3× less wire** |
| **Tool Discovery Index (200 tools)** | MCP `tools/list` | AXP `axp` index | **21× faster**, **34× smaller** |
| **Local UI Scene Compartmentalization** | — | `analyze_scene` | **78 µs** (zero LLM calls) |
| **Pure-Rust Local OCR** | — | `qppocr` Tiny | **33 ms** (zero C++/Python) |

## What This Suite Measures

- **End-to-End Desktop Computer Use (OSWorld 2.1)** — Runs matched tasks across all 10 OSWorld desktop domains (OS/System, VS Code, VLC, Thunderbird, LibreOffice Calc/Writer/Impress, Chrome, Multi-App Workflows, and GIMP) on the same Ubuntu Desktop VM and same LLM, scored by unmodified upstream OSWorld evaluators.
- **Zero-Plugin vs. Plugin-Accelerated Scaling** — Measures how much AXP-CU improves computer use out of the box with zero app-specific plugins, and how much further it scales when domain plugins are enabled.
- **Controlled Ablations** — Isolates structured accessibility, unchanged-screen caching, binary JPEG media streaming, and coordinate-guided visual grounding across repeated runs.
- **Protocol & Local Perception Micro-Benchmarks** — Measures AXP vs. MCP tool-discovery latency and payload size, pure-Rust UI scene compartmentalization (`analyze_scene`), and local OCR (`qppocr`) throughput.

## Quick Start

Run the unit and integration tests:

```sh
cargo test
```

Run the `fluxbench` protocol and local perception micro-benchmarks:

```sh
cargo bench
```

Run the reactive perception and scene-analysis benchmark loop:

```sh
cargo run --release -- reactive --mode all --duration-secs 10
```

Run the OSWorld 2.1 VM evaluation harness (requires a running OSWorld Ubuntu VM):

```sh
python3 osworld/run_real_osworld.py --help
```

## Full Report

Read [BENCHMARK_REPORT.md](BENCHMARK_REPORT.md) for the complete 20-task per-domain breakdown, 3-way zero-plugin vs. plugin comparison, 4-way controlled ablation, micro-benchmark tables, and honest limitations.

## Community

Join the [AXP Discord](https://discord.gg/c5zE47h6gE) to discuss benchmark methodology, submit reproducible runs, or ask questions.

## License

Licensed under [Apache-2.0](LICENSE).
