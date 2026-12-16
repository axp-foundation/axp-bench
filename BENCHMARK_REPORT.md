# OSWorld 2.1 Benchmark Report

## 1. 20-Task, 10-Domain Matched OSWorld 2.1 Summary (`axp-cu v0.9.0`)

Source: `results/v090-20task-10domain.json` (`test_nogdrive.json`, 2 tasks × all 10 domains, 18/20 unseen, `--max-steps 15`, `gemini-4-hydrogen`, Podman + KVM, unmodified upstream evaluators)

| Mode | Pass Rate | Avg Score | Mean Agent (s) | Mean Wall (s) | Exec (s) | Steps/Task | Scene Cache Hits | Total Tokens (Prompt / Out / Thoughts) | AXP Wire / Task | Model Payload / Task |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `visual-cu` (baseline) | 4/20 (20.0%) | 0.200 | 145.12 | 170.01 | 38.68 | 14.1 | 0.0 | 33,468 (18,533 / 5,834 / 9,101) | 8.38 MB | 11.19 MB |
| `axp-cu-hybrid` (`v0.9.0`) | **13/20 (65.0%)** | **0.650** | **95.29** | **123.20** | **6.25** | **12.4** | **2.5** | 51,331 (40,048 / 4,802 / 6,481) | **235.4 KB** | **333.1 KB** |

- **Headline deltas (`axp-cu-hybrid` v0.9.0 vs `visual-cu`):** **+45.0 pp** pass rate (**3.25×**), **1.52×** faster mean agent time, **6.19×** faster execution, **35.6×** less wire traffic (**-97.2%**), **33.6×** smaller model payload (**-97.0%**).

### Per-Task Breakdown (All 10 Domains)

| Domain | Task ID | `visual-cu` | `axp-cu-hybrid` (`v0.9.0`) | Wire Reduction |
| :--- | :--- | :---: | :---: | :---: |
| `os` | `94d95f96` | PASS · 103.6s · 18.61 MB | **PASS** · 113.1s · 66.9 KB | **278.4×** |
| `os` | `bedcedc4` | FAIL · 102.1s · 17.05 MB | **PASS** · 11.4s · 57.0 KB | **299.0×** |
| `libreoffice_calc` | `357ef137` | FAIL · 168.3s · 2.24 MB | FAIL · 132.5s · 152.1 KB | **14.8×** |
| `libreoffice_calc` | `42e0a640` | FAIL · 137.7s · 2.69 MB | **PASS** · 156.2s · 189.5 KB | **14.2×** |
| `libreoffice_writer` | `0810415c` | FAIL · 167.3s · 2.77 MB | **PASS** · 103.3s · 146.4 KB | **18.9×** |
| `libreoffice_writer` | `0a0faba3` | FAIL · 378.8s · 3.07 MB | FAIL · 133.5s · 201.4 KB | **15.2×** |
| `libreoffice_impress` | `5d901039` | FAIL · 343.8s · 9.32 MB | **PASS** · 103.6s · 248.2 KB | **37.5×** |
| `libreoffice_impress` | `550ce7e7` | FAIL · 213.7s · 1.94 MB | FAIL · 130.1s · 217.0 KB | **9.0×** |
| `chrome` | `bb5e4c0d` | FAIL · 99.3s · 3.47 MB | **PASS** · 84.7s · 171.8 KB | **20.2×** |
| `chrome` | `7b6c7e24` | FAIL · 144.9s · 3.62 MB | FAIL · 146.3s · 204.5 KB | **17.7×** |
| `vs_code` | `0ed39f63` | FAIL · 139.3s · 3.59 MB | **PASS** · 41.2s · 73.7 KB | **48.8×** |
| `vs_code` | `53ad5833` | FAIL · 92.6s · 5.83 MB | **PASS** · 21.7s · 57.6 KB | **101.2×** |
| `vlc` | `59f21cfb` | FAIL · 151.2s · 21.46 MB | **PASS** · 23.7s · 64.7 KB | **331.9×** |
| `vlc` | `8ba5ae7a` | FAIL · 128.7s · 21.34 MB | **PASS** · 113.0s · 446.3 KB | **47.8×** |
| `gimp` | `7a4deb26` | FAIL · 112.3s · 17.01 MB | FAIL · 154.9s · 414.3 KB | **41.1×** |
| `gimp` | `554785e9` | FAIL · 111.0s · 16.10 MB | FAIL · 69.6s · 73.6 KB | **218.8×** |
| `thunderbird` | `dfac9ee8` | FAIL · 97.9s · 4.90 MB | **PASS** · 147.3s · 994.0 KB | **4.9×** |
| `thunderbird` | `15c3b339` | PASS · 106.7s · 5.05 MB | **PASS** · 120.9s · 696.4 KB | **7.3×** |
| `multi_apps` | `2b9493d7` | PASS · 32.3s · 1.09 MB | FAIL · 52.3s · 59.9 KB | **18.3×** |
| `multi_apps` | `2c9fc0de` | PASS · 70.9s · 2.60 MB | **PASS** · 46.4s · 62.7 KB | **41.5×** |

## 2. 8-Task Matched OSWorld 2.1 Summary (`axp-cu v0.4.0`)

Source: `v040-8domain-matched.json`

| Mode | Pass Rate | Avg Score | Mean Agent (s) | Mean Wall (s) | Steps/Task | Tokens/Task | Wire Bytes/Task |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `visual-cu` | 5/8 (62%) | 0.625 | 148.11 | 171.27 | 12.5 | 21,294 | 7.32 MB |
| `axp-cu-hybrid` (raw matched) | 7/8 (88%) | 0.875 | 71.28 | 97.87 | 12.5 | 39,670 | 123.9 KB |

- **Raw matched comparison (`visual-cu` vs `axp-cu-hybrid`)**: 2.08x faster mean agent time, 59.10x lower mean wire bytes.

### Per-Task Breakdown

| Domain | Task ID | `visual-cu` Score | `visual-cu` Agent (s) | `visual-cu` Bytes | `axp-cu-hybrid` Score | `axp-cu-hybrid` Agent (s) | `axp-cu-hybrid` Bytes |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `os` | `13584542` | 1.00 | 84.35 | 11.73 MB | 1.00 | 47.06 | 71.0 KB |
| `libreoffice_calc` | `01b269ae` | 1.00 | 267.09 | 3.60 MB | 1.00 | 67.44 | 108.3 KB |
| `libreoffice_writer` | `0810415c` | 0.00 | 193.99 | 4.34 MB | 1.00 | 99.08 | 127.0 KB |
| `libreoffice_impress` | `04578141` | 0.00 | 163.32 | 6.72 MB | 1.00 | 97.22 | 323.9 KB |
| `chrome` | `030eeff7` | 1.00 | 192.50 | 3.94 MB | 1.00 | 48.10 | 82.2 KB |
| `vs_code` | `0512bb38` | 1.00 | 30.73 | 2.50 MB | 1.00 | 12.84 | 62.8 KB |
| `vlc` | `215dfd39` | 1.00 | 144.53 | 21.57 MB | 1.00 | 92.15 | 73.3 KB |
| `gimp` | `045bf3ff` | 0.00 | 108.37 | 4.19 MB | 0.00 | 106.39 | 142.9 KB |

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
python3 osworld/run_real_osworld.py --mode matched --tasks 10 --max-steps 10 --output results/v040-8domain-matched.json --resume

# v0.2.0 .docx retest on libreoffice_writer/0a0faba3
python3 osworld/run_real_osworld.py --mode axp-cu-hybrid --task-id libreoffice_writer/0a0faba3 --max-steps 10 --output results/p1a-docx-retest.json

# 5-domain 4-way controlled ablation (2 repeats)
python3 osworld/run_real_osworld.py --mode all --tasks 5 --repeats 2 --max-steps 15 --output results/v031-5domain-ablation-r2.json --resume

# Regenerate this report
python3 osworld/generate_report.py --matched v040-8domain-matched.json --ablation v031-5domain-ablation-r2.json --output /data/Projects/axp-bench/BENCHMARK_REPORT.md
```

### Methodological Caveats

- **Agent time vs. wall time**: `Agent (s)` sums `obs_ms + llm_ms + exec_ms + other_ms` and excludes OSWorld VM `reset_ms` and `eval_ms` overhead, which depend on container/QEMU startup.
- **Overlay disclosure**: The `v0.2.0` `.docx` overlay replaces only the retested `.docx` task(s) onto the raw matched run; both raw matched and overlaid pass rates are reported side by side.
- **Live LLM & VM variance**: All runs execute against live Gemini API endpoints and live Ubuntu 22.04 OSWorld VMs; latency and step counts vary across runs (reported as `mean ± sample stdev` when `N > 1`).
- **Controlled ablation scope**: The 5-domain 4-way ablation (2 repeats per task/mode) isolates protocol, media caching, structured a11y, and hybrid semantic+plugin execution on identical upstream OSWorld 2.1 tasks and unmodified evaluators. `AXP Wire` measures host-to-client traffic; `Model Payload` measures client-to-LLM payload bytes. `304 Hits` counts HTTP `304 Not Modified` responses from AXP's `/media/screen.jpg` `If-None-Match` cache.
