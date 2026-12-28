# Changelog

This changelog tracks what each axp-bench release adds, changes, and fixes.

Entries follow [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Releases follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security
- Updated third-party libraries that had known security problems.

### Fixed
- Browser timings no longer include runs that failed or are not supported.
- Desktop task runs that crash now count as failed, and speed is compared only on tasks that both sides finished.
- The MCP agent now sees why a tool failed, as the AXP agent already did.
- A task can no longer be passed by editing its own test, and commands that take too long are stopped.
- All desktop agents now get the same instructions, waiting time and memory of earlier steps, and every task starts on a fresh desktop. The published desktop results were measured before this change and need to be measured again.
- A run no longer continues forever when the model finds nothing on the screen.

## [0.1.0] - 2026-12-16

### Added
- **20-task 10-domain OSWorld 2.1 benchmark suite.** Added matched Visual CU vs. AXP-CU Hybrid evaluation across all 10 OSWorld desktop domains using unmodified upstream evaluators.
- **3-way zero-plugin vs. plugin ablation.** Added 5-domain comparison isolating Visual CU, AXP-CU Default (0 plugins), and AXP-CU + Plugins.
- **Protocol & local perception micro-benchmarks.** Added `fluxbench` benchmarks for AXP vs. MCP tool discovery (200 tools), `analyze_scene` UI compartmentalization, and `qppocr` pure-Rust local OCR.
- **Public documentation and light/dark SVG charts.** Added `README.md`, `BENCHMARK_REPORT.md`, and self-contained light/dark SVG visualizations under `docs/assets/`.
