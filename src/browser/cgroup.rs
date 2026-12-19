//! Linux cgroup v2 trial accounting and `/proc/<pid>/smaps_rollup` PSS sampling.
//!
//! Keeps PSS attribution strictly separate from cgroup memory totals and never sums RSS.

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// One mebibyte in bytes.
const BYTES_PER_MIB: f64 = 1_048_576.0;
static PROBE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors produced while discovering, configuring, sampling, or removing a trial cgroup.
#[derive(Debug)]
pub enum CgroupError {
    /// Underlying filesystem error.
    Io { path: PathBuf, source: io::Error },
    /// Malformed numeric field in a `/proc` or cgroup file.
    Parse { field: String, value: String },
    /// No writable delegated cgroup v2 parent directory was found.
    NotAvailable(String),
}

impl fmt::Display for CgroupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "cgroup I/O error at {}: {source}", path.display())
            }
            Self::Parse { field, value } => {
                write!(f, "failed to parse cgroup field '{field}' from '{value}'")
            }
            Self::NotAvailable(msg) => write!(f, "cgroup v2 unavailable: {msg}"),
        }
    }
}

impl Error for CgroupError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Process-level PSS breakdown parsed from `/proc/<pid>/smaps_rollup`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmapsRollup {
    /// Proportional set size in KiB.
    pub pss_kib: u64,
    /// Dirty proportional set size in KiB.
    pub pss_dirty_kib: u64,
    /// Anonymous proportional set size in KiB.
    pub pss_anon_kib: u64,
    /// File-backed proportional set size in KiB.
    pub pss_file_kib: u64,
}

/// Aggregated PSS across all live PIDs listed in a trial's `cgroup.procs`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessTreePss {
    /// Number of readable PIDs included in this sample.
    pub pid_count: usize,
    /// Sum of `Pss` in KiB.
    pub total_pss_kib: u64,
    /// Sum of `Pss_Dirty` in KiB.
    pub total_pss_dirty_kib: u64,
    /// Sum of `Pss_Anon` in KiB.
    pub total_pss_anon_kib: u64,
    /// Sum of `Pss_File` in KiB.
    pub total_pss_file_kib: u64,
}

/// CPU accounting parsed from cgroup v2 `cpu.stat`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuStat {
    /// Total CPU usage in microseconds.
    pub usage_usec: u64,
    /// User-space CPU usage in microseconds.
    pub user_usec: u64,
    /// Kernel-space CPU usage in microseconds.
    pub system_usec: u64,
}

/// Memory event counters parsed from cgroup v2 `memory.events`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEvents {
    /// Count of allocations below `memory.low`.
    pub low: u64,
    /// Count of allocations throttled by `memory.high`.
    pub high: u64,
    /// Count of allocations hitting `memory.max`.
    pub max: u64,
    /// Count of OOM conditions entered.
    pub oom: u64,
    /// Count of processes killed by the OOM killer.
    pub oom_kill: u64,
}

/// Point-in-time cgroup v2 resource sample.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MemorySample {
    /// Sample timestamp in nanoseconds relative to trial start.
    pub elapsed_ns: u64,
    /// Sample timestamp in whole milliseconds relative to trial start.
    #[serde(default)]
    pub elapsed_ms: u64,
    /// Value of `memory.current` in bytes.
    pub current_bytes: u64,
    /// Value of `memory.peak` in bytes (falls back to `current_bytes` if unavailable).
    pub peak_bytes: u64,
    /// `anon` field from `memory.stat` in bytes.
    pub anon_bytes: u64,
    /// `file` field from `memory.stat` in bytes.
    pub file_bytes: u64,
    /// `kernel` field from `memory.stat` in bytes.
    pub kernel_bytes: u64,
    /// `slab` field from `memory.stat` in bytes.
    pub slab_bytes: u64,
    /// Counters from `memory.events`.
    pub events: MemoryEvents,
    /// Counters from `cpu.stat`.
    pub cpu: CpuStat,
    /// `some avg10` from `memory.pressure`.
    pub memory_pressure_avg10: Option<f64>,
    /// `some avg10` from `cpu.pressure`.
    pub cpu_pressure_avg10: Option<f64>,
    /// `some avg10` from `io.pressure`.
    pub io_pressure_avg10: Option<f64>,
}

/// Completed accounting summary for one isolated benchmark trial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialAccounting {
    /// Path to the trial cgroup directory.
    pub cgroup_path: PathBuf,
    /// Ordered resource samples collected during the trial.
    pub samples: Vec<MemorySample>,
    /// Maximum observed cgroup memory in bytes.
    pub peak_bytes: u64,
    /// Trapezoidal integrated memory-time in `MiB * seconds`.
    pub integrated_mib_seconds: f64,
    /// Optional final process-tree PSS attribution snapshot.
    pub last_pss: Option<ProcessTreePss>,
    /// True if any OOM kill was recorded in `memory.events`.
    pub oom_killed: bool,
}

/// Extracts the unified cgroup v2 relative path from `/proc/self/cgroup` contents.
pub fn parse_self_cgroup_v2(content: &str) -> Option<String> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("0::") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Parses `Pss`, `Pss_Dirty`, `Pss_Anon`, and `Pss_File` (in KiB) from `smaps_rollup`.
pub fn parse_smaps_rollup(content: &str) -> Result<SmapsRollup, CgroupError> {
    let mut rollup = SmapsRollup::default();
    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val_token = rest.split_whitespace().next().unwrap_or("");
        match key {
            "Pss" => rollup.pss_kib = parse_u64_field(key, val_token)?,
            "Pss_Dirty" => rollup.pss_dirty_kib = parse_u64_field(key, val_token)?,
            "Pss_Anon" => rollup.pss_anon_kib = parse_u64_field(key, val_token)?,
            "Pss_File" => rollup.pss_file_kib = parse_u64_field(key, val_token)?,
            _ => {}
        }
    }
    Ok(rollup)
}

/// Parses `usage_usec`, `user_usec`, and `system_usec` from cgroup v2 `cpu.stat`.
pub fn parse_cpu_stat(content: &str) -> CpuStat {
    let mut stat = CpuStat::default();
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let (Some(k), Some(v)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(parsed) = v.parse::<u64>() else {
            continue;
        };
        match k {
            "usage_usec" => stat.usage_usec = parsed,
            "user_usec" => stat.user_usec = parsed,
            "system_usec" => stat.system_usec = parsed,
            _ => {}
        }
    }
    stat
}

/// Parses event counters from cgroup v2 `memory.events`.
pub fn parse_memory_events(content: &str) -> MemoryEvents {
    let mut events = MemoryEvents::default();
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let (Some(k), Some(v)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(parsed) = v.parse::<u64>() else {
            continue;
        };
        match k {
            "low" => events.low = parsed,
            "high" => events.high = parsed,
            "max" => events.max = parsed,
            "oom" => events.oom = parsed,
            "oom_kill" => events.oom_kill = parsed,
            _ => {}
        }
    }
    events
}

/// Parses `(anon, file, kernel, slab)` in bytes from cgroup v2 `memory.stat`.
pub fn parse_memory_stat(content: &str) -> (u64, u64, u64, u64) {
    let (mut anon, mut file, mut kernel, mut slab) = (0u64, 0u64, 0u64, 0u64);
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let (Some(k), Some(v)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(parsed) = v.parse::<u64>() else {
            continue;
        };
        match k {
            "anon" => anon = parsed,
            "file" => file = parsed,
            "kernel" => kernel = parsed,
            "slab" => slab = parsed,
            _ => {}
        }
    }
    (anon, file, kernel, slab)
}

/// Parses the `avg10` value from the `some` line of a cgroup v2 PSI pressure file.
pub fn parse_psi_some_avg10(content: &str) -> Option<f64> {
    for line in content.lines() {
        if !line.starts_with("some ") {
            continue;
        }
        for token in line.split_whitespace() {
            if let Some(val) = token.strip_prefix("avg10=") {
                return val.parse::<f64>().ok();
            }
        }
    }
    None
}

/// Computes trapezoidal integrated memory-time in `MiB * seconds` from `(elapsed_ns, bytes)` pairs.
pub fn integrate_mib_seconds(samples: &[(u64, u64)]) -> f64 {
    if samples.len() < 2 {
        return 0.0;
    }
    let mut total = 0.0;
    for pair in samples.windows(2) {
        let (t0, b0) = pair[0];
        let (t1, b1) = pair[1];
        if t1 <= t0 {
            continue;
        }
        let dt_secs = ((t1 - t0) as f64) / 1e9;
        let avg_mib = ((b0 as f64) + (b1 as f64)) * 0.5 / BYTES_PER_MIB;
        total += avg_mib * dt_secs;
    }
    total
}

/// Computes trapezoidal integrated memory-time in `MiB * seconds`, falling back
/// to `peak_mib * total_elapsed_s` when fewer than two distinct samples were
/// captured (for example, fast processes that exit before the second poll tick).
pub fn integrate_mib_seconds_or_peak(
    samples: &[(u64, u64)],
    peak_mib: f64,
    total_elapsed_ns: u64,
) -> f64 {
    if samples.len() >= 2 {
        let integrated = integrate_mib_seconds(samples);
        if integrated > 0.0 {
            return integrated;
        }
    }
    if !samples.is_empty() && peak_mib.is_finite() && peak_mib > 0.0 && total_elapsed_ns > 0 {
        peak_mib * ((total_elapsed_ns as f64) / 1_000_000_000.0)
    } else {
        0.0
    }
}

/// Discovers a writable delegated cgroup v2 parent directory for trial sub-cgroups.
pub fn discover_writable_cgroup_parent() -> Option<PathBuf> {
    let raw = fs::read_to_string("/proc/self/cgroup").ok()?;
    let rel = parse_self_cgroup_v2(&raw)?;
    let root = Path::new("/sys/fs/cgroup");
    let current = root.join(rel.trim_start_matches('/'));

    let mut candidates = Vec::new();
    candidates.push(current.clone());
    if let Some(parent) = current.parent()
        && parent.starts_with(root)
    {
        candidates.push(parent.to_path_buf());
    }

    candidates
        .into_iter()
        .find(|dir| is_writable_cgroup_dir(dir))
}

fn is_writable_cgroup_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let seq = PROBE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let probe_name = format!(".axp-bench-probe-{}-{seq}", std::process::id());
    let probe_path = dir.join(probe_name);
    match fs::create_dir(&probe_path) {
        Ok(()) => {
            let _ = fs::remove_dir(&probe_path);
            true
        }
        Err(_) => false,
    }
}

/// Handle to a per-trial Linux cgroup v2 directory.
#[derive(Debug, Clone)]
pub struct TrialCgroup {
    path: PathBuf,
}

impl TrialCgroup {
    /// Creates `axp-bench-<run_id>-<trial>` under `parent` and applies optional caps.
    pub fn create(
        parent: &Path,
        run_id: &str,
        trial: u64,
        memory_max_bytes: Option<u64>,
        pids_max: Option<u64>,
    ) -> Result<Self, CgroupError> {
        let sanitized = sanitize_component(run_id);
        let dir_name = format!("axp-bench-{sanitized}-{trial}");
        let path = parent.join(dir_name);
        fs::create_dir(&path).map_err(|source| CgroupError::Io {
            path: path.clone(),
            source,
        })?;
        let cg = Self { path };
        if let Some(limit) = memory_max_bytes
            && let Err(err) = cg.write_file("memory.max", &limit.to_string())
        {
            let _ = fs::remove_dir(&cg.path);
            return Err(err);
        }
        if let Some(limit) = pids_max
            && let Err(err) = cg.write_file("pids.max", &limit.to_string())
        {
            let _ = fs::remove_dir(&cg.path);
            return Err(err);
        }
        Ok(cg)
    }

    /// Returns the filesystem path of this trial cgroup.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Attaches a running child PID to this cgroup via `cgroup.procs`.
    pub fn attach_pid(&self, pid: u32) -> Result<(), CgroupError> {
        self.write_file("cgroup.procs", &pid.to_string())
    }

    /// Reads a point-in-time resource sample from the trial cgroup control files.
    pub fn sample(&self, elapsed_ns: u64) -> Result<MemorySample, CgroupError> {
        let current_bytes = self.read_u64("memory.current")?;
        let peak_bytes = self.read_u64("memory.peak").unwrap_or(current_bytes);
        let (anon_bytes, file_bytes, kernel_bytes, slab_bytes) = self
            .read_file_opt("memory.stat")
            .map(|c| parse_memory_stat(&c))
            .unwrap_or((0, 0, 0, 0));
        let events = self
            .read_file_opt("memory.events")
            .map(|c| parse_memory_events(&c))
            .unwrap_or_default();
        let cpu = self
            .read_file_opt("cpu.stat")
            .map(|c| parse_cpu_stat(&c))
            .unwrap_or_default();
        let memory_pressure_avg10 = self
            .read_file_opt("memory.pressure")
            .and_then(|c| parse_psi_some_avg10(&c));
        let cpu_pressure_avg10 = self
            .read_file_opt("cpu.pressure")
            .and_then(|c| parse_psi_some_avg10(&c));
        let io_pressure_avg10 = self
            .read_file_opt("io.pressure")
            .and_then(|c| parse_psi_some_avg10(&c));

        Ok(MemorySample {
            elapsed_ns,
            elapsed_ms: elapsed_ns / 1_000_000,
            current_bytes,
            peak_bytes,
            anon_bytes,
            file_bytes,
            kernel_bytes,
            slab_bytes,
            events,
            cpu,
            memory_pressure_avg10,
            cpu_pressure_avg10,
            io_pressure_avg10,
        })
    }

    /// Walks `cgroup.procs` and aggregates `/proc/<pid>/smaps_rollup` PSS metrics separately.
    ///
    /// Never sums RSS and never adds PSS to cgroup memory totals.
    pub fn sample_process_tree_pss(&self) -> Result<ProcessTreePss, CgroupError> {
        let procs = self.read_file("cgroup.procs")?;
        let mut total = ProcessTreePss::default();
        for line in procs.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let pid = parse_u64_field("cgroup.procs", trimmed)?;
            let rollup_path = PathBuf::from(format!("/proc/{pid}/smaps_rollup"));
            let content = match fs::read_to_string(&rollup_path) {
                Ok(c) => c,
                Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(3) => {
                    continue;
                }
                Err(source) => {
                    return Err(CgroupError::Io {
                        path: rollup_path,
                        source,
                    });
                }
            };
            let parsed = parse_smaps_rollup(&content)?;
            total.pid_count += 1;
            total.total_pss_kib = total.total_pss_kib.saturating_add(parsed.pss_kib);
            total.total_pss_dirty_kib = total
                .total_pss_dirty_kib
                .saturating_add(parsed.pss_dirty_kib);
            total.total_pss_anon_kib = total.total_pss_anon_kib.saturating_add(parsed.pss_anon_kib);
            total.total_pss_file_kib = total.total_pss_file_kib.saturating_add(parsed.pss_file_kib);
        }
        Ok(total)
    }

    /// Kills any remaining processes via `cgroup.kill` (if present) and removes the directory.
    pub fn kill_and_remove(&self) -> Result<(), CgroupError> {
        let kill_path = self.path.join("cgroup.kill");
        if kill_path.exists() {
            let _ = fs::write(&kill_path, "1");
        }
        let mut attempts = 0u32;
        loop {
            match fs::remove_dir(&self.path) {
                Ok(()) => return Ok(()),
                Err(source) if source.raw_os_error() == Some(16) && attempts < 100 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(source) => {
                    return Err(CgroupError::Io {
                        path: self.path.clone(),
                        source,
                    });
                }
            }
        }
    }

    fn write_file(&self, name: &str, value: &str) -> Result<(), CgroupError> {
        let path = self.path.join(name);
        fs::write(&path, value).map_err(|source| CgroupError::Io { path, source })
    }

    fn read_file(&self, name: &str) -> Result<String, CgroupError> {
        let path = self.path.join(name);
        fs::read_to_string(&path).map_err(|source| CgroupError::Io { path, source })
    }

    fn read_file_opt(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path.join(name)).ok()
    }

    fn read_u64(&self, name: &str) -> Result<u64, CgroupError> {
        let raw = self.read_file(name)?;
        parse_u64_field(name, raw.trim())
    }
}

fn parse_u64_field(field: &str, value: &str) -> Result<u64, CgroupError> {
    value.parse::<u64>().map_err(|_| CgroupError::Parse {
        field: field.to_owned(),
        value: value.to_owned(),
    })
}

fn sanitize_component(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "run".to_owned()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_self_cgroup_v2_extracts_unified_path() {
        let sample = "0::/user.slice/user-1000.slice/session-1.scope/app.slice\n";
        assert_eq!(
            parse_self_cgroup_v2(sample),
            Some("/user.slice/user-1000.slice/session-1.scope/app.slice".to_owned())
        );
        assert_eq!(parse_self_cgroup_v2("2:cpu:/foo\n"), None);
    }

    #[test]
    fn parse_smaps_rollup_reads_pss_fields_only() {
        let sample = "\
7f0000000000-7f0000100000 ---p 00000000 00:00 0 [rollup]
Rss:              20480 kB
Pss:              10240 kB
Pss_Dirty:         4096 kB
Pss_Anon:          3072 kB
Pss_File:          7168 kB
Shared_Clean:      5120 kB
";
        let parsed = parse_smaps_rollup(sample).unwrap();
        assert_eq!(
            parsed,
            SmapsRollup {
                pss_kib: 10240,
                pss_dirty_kib: 4096,
                pss_anon_kib: 3072,
                pss_file_kib: 7168,
            }
        );
    }

    #[test]
    fn parse_cpu_stat_and_memory_events() {
        let cpu = "usage_usec 150000\nuser_usec 110000\nsystem_usec 40000\nnr_periods 10\n";
        assert_eq!(
            parse_cpu_stat(cpu),
            CpuStat {
                usage_usec: 150_000,
                user_usec: 110_000,
                system_usec: 40_000,
            }
        );

        let ev = "low 0\nhigh 2\nmax 1\noom 3\noom_kill 1\n";
        assert_eq!(
            parse_memory_events(ev),
            MemoryEvents {
                low: 0,
                high: 2,
                max: 1,
                oom: 3,
                oom_kill: 1,
            }
        );
    }

    #[test]
    fn parse_memory_stat_and_psi() {
        let stat = "anon 1024\nfile 2048\nkernel 512\nslab 256\n";
        assert_eq!(parse_memory_stat(stat), (1024, 2048, 512, 256));

        let psi = "some avg10=1.25 avg60=0.50 avg300=0.10 total=1234\nfull avg10=0.00\n";
        assert_eq!(parse_psi_some_avg10(psi), Some(1.25));
    }

    #[test]
    fn integrate_mib_seconds_trapezoidal() {
        // 0s -> 10 MiB, 2s -> 20 MiB, 4s -> 20 MiB
        // Trap 1: avg 15 MiB * 2s = 30 MiB-s
        // Trap 2: avg 20 MiB * 2s = 40 MiB-s
        // Total = 70 MiB-s
        let mib = 1_048_576u64;
        let samples = [
            (0, 10 * mib),
            (2_000_000_000, 20 * mib),
            (4_000_000_000, 20 * mib),
        ];
        let integrated = integrate_mib_seconds(&samples);
        assert!((integrated - 70.0).abs() < 1e-9);
        assert_eq!(integrate_mib_seconds(&[]), 0.0);
        assert_eq!(integrate_mib_seconds(&[(0, mib)]), 0.0);
    }

    #[test]
    fn integrate_mib_seconds_sub_millisecond_nonzero() {
        // 0 ns -> 16 MiB, 500_000 ns (0.5 ms) -> 16 MiB
        // Expected: 16 MiB * 0.0005 s = 0.008 MiB-s
        let mib = 1_048_576u64;
        let samples = [(0, 16 * mib), (500_000, 16 * mib)];
        let integrated = integrate_mib_seconds(&samples);
        assert!(integrated > 0.0);
        assert!((integrated - 0.008).abs() < 1e-12);
    }

    #[test]
    fn integrate_mib_seconds_or_peak_uses_single_sample_fallback() {
        let mib = 1_048_576u64;
        // Single sample at t=0, peak 12.5 MiB, elapsed 4 ms -> 0.05 MiB*s.
        let single = [(0, 12 * mib)];
        let val = integrate_mib_seconds_or_peak(&single, 12.5, 4_000_000);
        assert!(val > 0.0);
        assert!((val - 0.05).abs() < 1e-12);

        // Two samples delegate to trapezoidal integration.
        let pair = [(0, 10 * mib), (2_000_000_000, 20 * mib)];
        let trap = integrate_mib_seconds_or_peak(&pair, 25.0, 2_000_000_000);
        assert!((trap - 30.0).abs() < 1e-9);

        // Empty samples, zero peak, or zero elapsed return 0.0.
        assert_eq!(integrate_mib_seconds_or_peak(&[], 12.5, 4_000_000), 0.0);
        assert_eq!(integrate_mib_seconds_or_peak(&single, 0.0, 4_000_000), 0.0);
        assert_eq!(integrate_mib_seconds_or_peak(&single, 12.5, 0), 0.0);
    }
}
