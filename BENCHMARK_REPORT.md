# OSWorld 2.1 Benchmark Report

## 1. 10-Task Matched OSWorld 2.1 Summary

Source: `osworld-5domain-matched.json` + `p1a-docx-retest.json`

| Mode | Pass Rate | Avg Score | Mean Agent (s) | Mean Wall (s) | Steps/Task | Tokens/Task | Wire Bytes/Task |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `visual-cu` | 4/10 (40%) | 0.400 | 139.82 | 159.75 | 9.2 | 18,819 | 7.76 MB |
| `axp-cu-hybrid` (raw matched) | 8/10 (80%) | 0.800 | 64.28 | 85.46 | 7.3 | 15,410 | 200.1 KB |
| `axp-cu-hybrid` (`v0.2.0` `.docx` overlay)[^1] | 9/10 (90%) | 0.900 | 88.29 | 108.17 | 7.3 | 17,350 | 200.9 KB |

- **Raw matched comparison (`visual-cu` vs `axp-cu-hybrid`)**: 2.18x faster mean agent time, 38.81x lower mean wire bytes.
[^1]: Overlays 1 retested `.docx` task(s) from `p1a-docx-retest.json` (`libreoffice_writer/0a0faba3-5580-44df-965d-f562a99b291c`) onto the raw matched run.

### Per-Task Breakdown

| Domain | Task ID | `visual-cu` Score | `visual-cu` Agent (s) | `visual-cu` Bytes | `axp-cu-hybrid` Score | `axp-cu-hybrid` Agent (s) | `axp-cu-hybrid` Bytes |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `os` | `13584542` | 1.00 | 123.05 | 17.60 MB | 1.00 | 48.12 | 111.1 KB |
| `libreoffice_calc` | `01b269ae` | 1.00 | 168.04 | 18.57 MB | 1.00 | 73.09 | 276.6 KB |
| `libreoffice_writer` | `0810415c` | 0.00 | 125.47 | 4.59 MB | 1.00 | 81.39 | 237.3 KB |
| `chrome` | `030eeff7` | 0.00 | 86.31 | 4.25 MB | 1.00 | 62.43 | 154.6 KB |
| `vs_code` | `0512bb38` | 1.00 | 69.29 | 5.23 MB | 1.00 | 11.50 | 77.2 KB |
| `os` | `23393935` | 1.00 | 34.71 | 8.10 MB | 1.00 | 18.40 | 102.8 KB |
| `libreoffice_calc` | `0326d92d` | 0.00 | 246.41 | 8.18 MB | 0.00 | 136.46 | 352.4 KB |
| `libreoffice_writer` | `0a0faba3` | 0.00 | 361.06 | 2.88 MB | 0.00 -> 1.00[^1] | 163.45 (403.56) | 306.7 KB (314.6 KB) |
| `chrome` | `06fe7178` | 0.00 | 98.10 | 4.31 MB | 1.00 | 11.66 | 250.5 KB |
| `vs_code` | `0ed39f63` | 0.00 | 85.72 | 3.93 MB | 1.00 | 36.28 | 131.6 KB |

## 2. 5-Domain 4-Way Controlled Ablation (40 runs, 2 repeats)

Source: `v031-5domain-ablation-r2.json`

| Mode | Pass (k/N) | Avg Score | Agent (s) | Wall (s) | Obs (ms) | LLM (ms) | Exec (ms) | Steps | 304 Hits | Tokens | AXP Wire | Model Payload |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `visual-cu` | 7/10 (70%) | 0.70 ± 0.48 | 152.62 ± 94.99 | 175.39 ± 96.23 | 0 ± 1 | 110960 ± 76059 | 41659 ± 21490 | 13.4 ± 3.8 | 0.0 ± 0.0 | 23,321 ± 13,025 | 9.26 MB ± 7.38 MB | 12.36 MB ± 9.84 MB |
| `axp-cu-streaming` | 8/10 (80%) | 0.80 ± 0.42 | 150.87 ± 102.31 | 173.62 ± 105.35 | 639 ± 224 | 133212 ± 95397 | 16898 ± 12547 | 12.1 ± 3.4 | 0.5 ± 0.7 | 30,677 ± 20,032 | 970.9 KB ± 485.0 KB | 1.31 MB ± 652.8 KB |
| `axp-cu-structured` | 6/10 (60%) | 0.60 ± 0.52 | 216.65 ± 140.48 | 238.73 ± 138.47 | 8818 ± 7076 | 183927 ± 125928 | 23773 ± 29898 | 13.0 ± 2.8 | 1.2 ± 1.1 | 30,448 ± 12,602 | 1.14 MB ± 528.1 KB | 1.54 MB ± 709.9 KB |
| `axp-cu-hybrid` | 10/10 (100%) | 1.00 ± 0.00 | 63.34 ± 31.84 | 86.43 ± 32.24 | 8634 ± 4646 | 51742 ± 28388 | 2850 ± 1351 | 11.8 ± 4.8 | 0.0 ± 0.0 | 36,033 ± 17,018 | 104.1 KB ± 43.4 KB | 207.4 KB ± 84.0 KB |

### Per-Task Ablation Breakdown

| Domain | Task | Mode | Pass (k/N) | Agent (s) | Obs (ms) | LLM (ms) | Exec (ms) | Steps | 304 Hits | AXP Wire | Model Payload |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `os` | `13584542` | `visual-cu` | 2/2 (100%) | 126.70 ± 16.52 | 0 ± 0 | 81702 ± 6613 | 44996 ± 9905 | 13.0 ± 1.4 | 0.0 ± 0.0 | 18.15 MB ± 932.5 KB | 24.20 MB ± 1.24 MB |
| `os` | `13584542` | `axp-cu-streaming` | 2/2 (100%) | 66.40 ± 12.70 | 748 ± 78 | 46521 ± 16112 | 19017 ± 3485 | 8.5 ± 2.1 | 1.5 ± 0.7 | 421.4 KB ± 48.4 KB | 575.1 KB ± 67.9 KB |
| `os` | `13584542` | `axp-cu-structured` | 2/2 (100%) | 117.94 ± 34.09 | 5068 ± 586 | 84669 ± 29995 | 28071 ± 3508 | 13.0 ± 2.8 | 2.5 ± 0.7 | 608.3 KB ± 158.6 KB | 834.8 KB ± 217.9 KB |
| `os` | `13584542` | `axp-cu-hybrid` | 2/2 (100%) | 60.28 ± 7.61 | 8871 ± 1270 | 47664 ± 8292 | 3605 ± 1974 | 14.0 ± 1.4 | 0.0 ± 0.0 | 74.0 KB ± 11.9 KB | 186.9 KB ± 16.6 KB |
| `libreoffice_calc` | `01b269ae` | `visual-cu` | 2/2 (100%) | 303.44 ± 62.30 | 2 ± 2 | 227309 ± 51731 | 76132 ± 10568 | 15.0 ± 0.0 | 0.0 ± 0.0 | 16.40 MB ± 7.15 MB | 21.87 MB ± 9.53 MB |
| `libreoffice_calc` | `01b269ae` | `axp-cu-streaming` | 2/2 (100%) | 296.13 ± 38.44 | 830 ± 288 | 256871 ± 48156 | 38306 ± 9427 | 15.0 ± 0.0 | 0.0 ± 0.0 | 1.48 MB ± 502.3 KB | 2.00 MB ± 667.6 KB |
| `libreoffice_calc` | `01b269ae` | `axp-cu-structured` | 1/2 (50%) | 398.09 ± 43.73 | 19830 ± 10607 | 313396 ± 90228 | 64731 ± 57100 | 15.0 ± 0.0 | 2.0 ± 1.4 | 1.82 MB ± 173.9 KB | 2.46 MB ± 226.5 KB |
| `libreoffice_calc` | `01b269ae` | `axp-cu-hybrid` | 2/2 (100%) | 67.16 ± 9.08 | 15160 ± 2339 | 49206 ± 6264 | 2681 ± 481 | 13.0 ± 2.8 | 0.0 ± 0.0 | 159.9 KB ± 4.1 KB | 303.1 KB ± 29.9 KB |
| `libreoffice_writer` | `0810415c` | `visual-cu` | 0/2 (0%) | 151.30 ± 88.72 | 0 ± 0 | 116638 ± 89293 | 34657 ± 570 | 15.0 ± 0.0 | 0.0 ± 0.0 | 3.84 MB ± 698.9 KB | 5.13 MB ± 931.8 KB |
| `libreoffice_writer` | `0810415c` | `axp-cu-streaming` | 0/2 (0%) | 225.61 ± 35.03 | 552 ± 14 | 215495 ± 34568 | 9439 ± 478 | 15.0 ± 0.0 | 1.0 ± 0.0 | 1.45 MB ± 6.2 KB | 1.96 MB ± 8.8 KB |
| `libreoffice_writer` | `0810415c` | `axp-cu-structured` | 0/2 (0%) | 303.13 ± 57.48 | 9063 ± 503 | 284068 ± 58095 | 9866 ± 112 | 15.0 ± 0.0 | 0.5 ± 0.7 | 1.51 MB ± 63.0 KB | 2.04 MB ± 84.7 KB |
| `libreoffice_writer` | `0810415c` | `axp-cu-hybrid` | 2/2 (100%) | 102.68 ± 19.80 | 9906 ± 2143 | 88367 ± 21126 | 4290 ± 828 | 15.0 ± 0.0 | 0.0 ± 0.0 | 141.0 KB ± 9.6 KB | 276.9 KB ± 2.4 KB |
| `chrome` | `030eeff7` | `visual-cu` | 1/2 (50%) | 114.06 ± 23.54 | 0 ± 0 | 81743 ± 22556 | 32318 ± 983 | 15.0 ± 0.0 | 0.0 ± 0.0 | 3.96 MB ± 546.1 KB | 5.28 MB ± 728.1 KB |
| `chrome` | `030eeff7` | `axp-cu-streaming` | 2/2 (100%) | 118.45 ± 5.47 | 704 ± 283 | 106911 ± 7996 | 10704 ± 2232 | 13.5 ± 2.1 | 0.0 ± 0.0 | 907.0 KB ± 87.4 KB | 1.23 MB ± 120.5 KB |
| `chrome` | `030eeff7` | `axp-cu-structured` | 2/2 (100%) | 81.02 ± 40.38 | 4396 ± 1773 | 68920 ± 36253 | 7573 ± 2346 | 10.0 ± 2.8 | 0.0 ± 0.0 | 698.6 KB ± 198.9 KB | 947.6 KB ± 271.1 KB |
| `chrome` | `030eeff7` | `axp-cu-hybrid` | 2/2 (100%) | 74.28 ± 2.14 | 7245 ± 1354 | 64373 ± 3689 | 2542 ± 196 | 14.0 ± 1.4 | 0.0 ± 0.0 | 94.5 KB ± 13.0 KB | 189.9 KB ± 23.3 KB |
| `vs_code` | `0512bb38` | `visual-cu` | 2/2 (100%) | 67.60 ± 65.97 | 0 ± 0 | 47409 ± 47201 | 20193 ± 18766 | 9.0 ± 8.5 | 0.0 ± 0.0 | 3.96 MB ± 2.45 MB | 5.29 MB ± 3.27 MB |
| `vs_code` | `0512bb38` | `axp-cu-streaming` | 2/2 (100%) | 47.76 ± 17.32 | 361 ± 69 | 40261 ± 15827 | 7024 ± 1423 | 8.5 ± 2.1 | 0.0 ± 0.0 | 600.6 KB ± 20.4 KB | 812.6 KB ± 31.5 KB |
| `vs_code` | `0512bb38` | `axp-cu-structured` | 1/2 (50%) | 183.07 ± 174.00 | 5735 ± 2334 | 168584 ± 169648 | 8625 ± 2008 | 12.0 ± 4.2 | 1.0 ± 0.0 | 1.05 MB ± 485.5 KB | 1.42 MB ± 656.1 KB |
| `vs_code` | `0512bb38` | `axp-cu-hybrid` | 2/2 (100%) | 12.32 ± 0.17 | 1987 ± 201 | 9099 ± 14 | 1131 ± 358 | 3.0 ± 0.0 | 0.0 ± 0.0 | 51.4 KB ± 7.6 KB | 80.3 KB ± 9.9 KB |

## 3. Reproducibility Commands & Methodological Caveats

### Reproducibility Commands

```bash
# 10-task matched OSWorld 2.1 run (visual-cu vs axp-cu-hybrid)
python3 osworld/run_real_osworld.py --mode matched --tasks 10 --max-steps 10 --output results/osworld-5domain-matched.json --resume

# v0.2.0 .docx retest on libreoffice_writer/0a0faba3
python3 osworld/run_real_osworld.py --mode axp-cu-hybrid --task-id libreoffice_writer/0a0faba3 --max-steps 10 --output results/p1a-docx-retest.json

# 5-domain 4-way controlled ablation (2 repeats)
python3 osworld/run_real_osworld.py --mode all --tasks 5 --repeats 2 --max-steps 15 --output results/v031-5domain-ablation-r2.json --resume

# Regenerate this report
python3 osworld/generate_report.py --matched osworld-5domain-matched.json --retest p1a-docx-retest.json --ablation v031-5domain-ablation-r2.json --output /data/Projects/axp-bench/BENCHMARK_REPORT.md
```

### Methodological Caveats

- **Agent time vs. wall time**: `Agent (s)` sums `obs_ms + llm_ms + exec_ms + other_ms` and excludes OSWorld VM `reset_ms` and `eval_ms` overhead, which depend on container/QEMU startup.
- **Overlay disclosure**: The `v0.2.0` `.docx` overlay replaces only the retested `.docx` task(s) onto the raw matched run; both raw matched and overlaid pass rates are reported side by side.
- **Live LLM & VM variance**: All runs execute against live Gemini API endpoints and live Ubuntu 22.04 OSWorld VMs; latency and step counts vary across runs (reported as `mean ± sample stdev` when `N > 1`).
- **Controlled ablation scope**: The 5-domain 4-way ablation (2 repeats per task/mode) isolates protocol, media caching, structured a11y, and hybrid semantic+plugin execution on identical upstream OSWorld 2.1 tasks and unmodified evaluators. `AXP Wire` measures host-to-client traffic; `Model Payload` measures client-to-LLM payload bytes. `304 Hits` counts HTTP `304 Not Modified` responses from AXP's `/media/screen.jpg` `If-None-Match` cache.
