//! Subprocess benchmark adapter for `axp-browser bench-core`.
//!
//! Spawns `axp-browser bench-core --portal <url> --fixture <B01|B02|B03>`,
//! attaches the child PID to a per-trial Linux cgroup v2 when writable (falling
//! back honestly to direct `/proc/<pid>/smaps_rollup` polling on a `5 ms`
//! interval with initial, stdout-EOF, and final snapshots), and parses the
//! stdout JSON summary emitted by `bench-core`.
//!
//! Because `bench-core` runs as a single-shot CLI invocation without separate
//! startup and navigation phases, `cold_start_ms == total_ms`.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use crate::browser::cgroup::{
    TrialCgroup, discover_writable_cgroup_parent, integrate_mib_seconds_or_peak,
};

use super::types::{
    AdapterError, BoxFuture, BrowserAdapter, LifecycleTimings, TrialOutcome, TrialRequest,
    WireCounters, record_memory_snapshot,
};

const BYTES_PER_MIB: f64 = 1_048_576.0;
const KIB_PER_MIB: f64 = 1024.0;
const INITIAL_SAMPLE_DELAY_MS: u64 = 1;
const SAMPLE_INTERVAL_MS: u64 = 5;

/// JSON summary emitted on stdout by `axp-browser bench-core`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxpCoreSummary {
    /// Fixture identifier executed by `bench-core`.
    pub fixture: String,
    /// True when the renderer-side fixture check succeeded.
    pub ok: bool,
    /// Number of semantic nodes observed in the initial patch.
    pub nodes_observed: usize,
    /// Number of matching nodes returned by query/find checks.
    pub matches: usize,
    /// Number of interactive actions issued.
    pub actions: usize,
    /// Raw JSON or diagnostic detail string.
    pub detail: String,
}

/// Builds the CLI arguments passed to `axp-browser` for a `bench-core` trial.
pub fn build_axp_core_args(portal_base_url: &str, fixture: &str) -> Vec<String> {
    vec![
        "bench-core".to_owned(),
        "--portal".to_owned(),
        portal_base_url.trim_end_matches('/').to_owned(),
        "--fixture".to_owned(),
        fixture.to_owned(),
    ]
}

/// Parses the JSON [`AxpCoreSummary`] from the last non-empty stdout line.
pub fn parse_axp_core_summary(stdout: &str) -> Result<AxpCoreSummary, AdapterError> {
    let line = stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| {
            AdapterError::Protocol("axp-browser bench-core produced empty stdout".to_owned())
        })?;
    serde_json::from_str::<AxpCoreSummary>(line).map_err(|err| {
        AdapterError::Protocol(format!(
            "invalid axp-browser bench-core summary '{line}': {err}"
        ))
    })
}

/// Adapter running `axp-browser bench-core` as a per-trial subprocess.
#[derive(Debug, Clone)]
pub struct AxpCoreAdapter {
    id: String,
    binary: PathBuf,
}

impl AxpCoreAdapter {
    /// Creates a new `AxpCoreAdapter` for `baseline_id` invoking `binary`.
    pub fn new(baseline_id: impl Into<String>, binary: impl Into<PathBuf>) -> Self {
        Self {
            id: baseline_id.into(),
            binary: binary.into(),
        }
    }

    async fn execute_trial(&self, req: &TrialRequest) -> Result<TrialOutcome, AdapterError> {
        match req.fixture.as_str() {
            "B01" | "B02" | "B03" | "B04" | "B05" | "B06" | "B07" | "B08" | "B09" | "B10"
            | "B11" | "B12" | "B13" | "B14" | "B15" => {}
            other => {
                return Err(AdapterError::Unsupported(format!(
                    "fixture '{other}' is not supported by AxpCoreAdapter"
                )));
            }
        }

        let timeout = Duration::from_millis(req.timeout_ms.max(1_000));
        let binary = req.binary_path.as_deref().unwrap_or(&self.binary);
        let mem_cap_bytes = req.memory_cap_mib.saturating_mul(1_048_576);
        let cgroup = discover_writable_cgroup_parent().and_then(|parent| {
            TrialCgroup::create(
                &parent,
                &format!("{}-s{}", req.baseline, req.seed),
                req.repetition as u64,
                Some(mem_cap_bytes),
                None,
            )
            .ok()
        });

        let args = build_axp_core_args(&req.portal_base_url, &req.fixture);
        let t_total = Instant::now();
        let child = Command::new(binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| AdapterError::Spawn(format!("{}: {e}", binary.display())))?;

        let pid = child.id();
        let cgroup_isolated = match (cgroup.as_ref(), pid) {
            (Some(cg), Some(p)) => cg.attach_pid(p).is_ok(),
            _ => false,
        };

        let mut guard = CoreProcessGuard {
            child: Some(child),
            cgroup,
            cgroup_isolated,
        };

        let mut stdout_task = guard.take_stdout().map(|mut out| {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let _ = out.read_to_end(&mut buf).await;
                buf
            })
        });
        let stderr_task = guard.take_stderr().map(|mut err| {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let _ = err.read_to_end(&mut buf).await;
                buf
            })
        });

        let mut mem_samples: Vec<(u64, u64)> = Vec::new();
        let mut peak_bytes: u64 = 0;
        let mut pss_kib: u64 = 0;
        let mut oom_events: u64 = 0;
        let mut stdout_bytes: Option<Vec<u8>> = None;

        // Initial sample right after spawn so fast sub-50ms runs never miss PSS.
        record_memory_snapshot(
            guard.cgroup.as_ref(),
            guard.cgroup_isolated,
            pid,
            0,
            &mut mem_samples,
            &mut peak_bytes,
            &mut pss_kib,
            &mut oom_events,
        );

        let wait_res = wait_with_sampling(
            &mut guard,
            pid,
            t_total,
            timeout,
            &mut stdout_task,
            &mut stdout_bytes,
            &mut mem_samples,
            &mut peak_bytes,
            &mut pss_kib,
            &mut oom_events,
        )
        .await;

        let total_elapsed = t_total.elapsed();
        let total_elapsed_ns = u64::try_from(total_elapsed.as_nanos()).unwrap_or(u64::MAX);
        record_memory_snapshot(
            guard.cgroup.as_ref(),
            guard.cgroup_isolated,
            pid,
            total_elapsed_ns,
            &mut mem_samples,
            &mut peak_bytes,
            &mut pss_kib,
            &mut oom_events,
        );

        let total_ms = total_elapsed.as_secs_f64() * 1000.0;
        let peak_mib = if guard.cgroup_isolated && peak_bytes > 0 {
            (peak_bytes as f64) / BYTES_PER_MIB
        } else {
            (pss_kib as f64) / KIB_PER_MIB
        };
        let mib_seconds = integrate_mib_seconds_or_peak(&mem_samples, peak_mib, total_elapsed_ns);

        guard.shutdown().await;

        let stdout_bytes = match stdout_bytes {
            Some(bytes) => bytes,
            None => drain_task_bounded(stdout_task).await,
        };
        let stderr_bytes = drain_task_bounded(stderr_task).await;

        let error = match wait_res {
            Ok(status) => {
                let stdout_str = String::from_utf8_lossy(&stdout_bytes);
                let stderr_str = String::from_utf8_lossy(&stderr_bytes);
                match parse_axp_core_summary(&stdout_str) {
                    Ok(summary) if summary.ok && status.success() => None,
                    Ok(summary) => Some(if summary.detail.trim().is_empty() {
                        format!(
                            "axp-browser bench-core failed (status={status}, ok={})",
                            summary.ok
                        )
                    } else {
                        summary.detail
                    }),
                    Err(err) => {
                        let stderr_trimmed = stderr_str.trim();
                        if stderr_trimmed.is_empty() {
                            Some(format!("{err} (exit={status})"))
                        } else {
                            Some(format!("{err} (exit={status}): {stderr_trimmed}"))
                        }
                    }
                }
            }
            Err(err) => Some(err.to_string()),
        };

        Ok(TrialOutcome {
            supported: true,
            cgroup_isolated,
            timings: LifecycleTimings {
                cold_start_ms: total_ms,
                nav_to_ready_ms: 0.0,
                action_ms: 0.0,
                total_ms,
            },
            wire: WireCounters {
                wire_bytes_sent: 0,
                wire_bytes_received: stdout_bytes.len() as u64,
            },
            mib_seconds,
            peak_mib,
            pss_kib,
            oom_events,
            error,
        })
    }
}

impl BrowserAdapter for AxpCoreAdapter {
    fn id(&self) -> &str {
        &self.id
    }

    fn run_trial<'a>(
        &'a self,
        req: &'a TrialRequest,
    ) -> BoxFuture<'a, Result<TrialOutcome, AdapterError>> {
        Box::pin(self.execute_trial(req))
    }
}

struct CoreProcessGuard {
    child: Option<Child>,
    cgroup: Option<TrialCgroup>,
    cgroup_isolated: bool,
}

impl CoreProcessGuard {
    fn take_stdout(&mut self) -> Option<tokio::process::ChildStdout> {
        self.child.as_mut().and_then(|c| c.stdout.take())
    }

    fn take_stderr(&mut self) -> Option<tokio::process::ChildStderr> {
        self.child.as_mut().and_then(|c| c.stderr.take())
    }

    async fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        }
        if let Some(cg) = self.cgroup.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = cg.kill_and_remove();
            })
            .await;
        }
    }
}

impl Drop for CoreProcessGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
        if let Some(cg) = self.cgroup.take() {
            let _ = cg.kill_and_remove();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn wait_with_sampling(
    guard: &mut CoreProcessGuard,
    pid: Option<u32>,
    t_total: Instant,
    timeout: Duration,
    stdout_task: &mut Option<tokio::task::JoinHandle<Vec<u8>>>,
    stdout_bytes: &mut Option<Vec<u8>>,
    mem_samples: &mut Vec<(u64, u64)>,
    peak_bytes: &mut u64,
    pss_kib: &mut u64,
    oom_events: &mut u64,
) -> Result<std::process::ExitStatus, AdapterError> {
    let mut sampler = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_millis(INITIAL_SAMPLE_DELAY_MS),
        Duration::from_millis(SAMPLE_INTERVAL_MS),
    );
    sampler.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    loop {
        if let Some(child) = guard.child.as_mut() {
            let wait_stdout = stdout_task.is_some();
            tokio::select! {
                biased;
                bytes = join_stdout(stdout_task), if wait_stdout => {
                    *stdout_task = None;
                    *stdout_bytes = Some(bytes);
                    // Capture warm PSS right as stdout hits EOF, before child.wait() reaps the process.
                    let elapsed_ns =
                        u64::try_from(t_total.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    record_memory_snapshot(
                        guard.cgroup.as_ref(),
                        guard.cgroup_isolated,
                        pid,
                        elapsed_ns,
                        mem_samples,
                        peak_bytes,
                        pss_kib,
                        oom_events,
                    );
                }
                res = child.wait() => {
                    guard.child = None;
                    return res.map_err(AdapterError::Io);
                }
                _ = &mut deadline => {
                    let elapsed_ns =
                        u64::try_from(t_total.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    record_memory_snapshot(
                        guard.cgroup.as_ref(),
                        guard.cgroup_isolated,
                        pid,
                        elapsed_ns,
                        mem_samples,
                        peak_bytes,
                        pss_kib,
                        oom_events,
                    );
                    return Err(AdapterError::Timeout(
                        "axp-browser bench-core timed out".to_owned(),
                    ));
                }
                _ = sampler.tick() => {
                    let elapsed_ns =
                        u64::try_from(t_total.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    record_memory_snapshot(
                        guard.cgroup.as_ref(),
                        guard.cgroup_isolated,
                        pid,
                        elapsed_ns,
                        mem_samples,
                        peak_bytes,
                        pss_kib,
                        oom_events,
                    );
                }
            }
        } else {
            return Err(AdapterError::Spawn("child handle missing".to_owned()));
        }
    }
}

async fn join_stdout(task: &mut Option<tokio::task::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    match task.as_mut() {
        Some(handle) => handle.await.unwrap_or_default(),
        None => std::future::pending().await,
    }
}

async fn drain_task_bounded(task: Option<tokio::task::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    let Some(mut task) = task else {
        return Vec::new();
    };
    match tokio::time::timeout(Duration::from_secs(3), &mut task).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => Vec::new(),
        Err(_) => {
            task.abort();
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_axp_core_args_formats_portal_and_fixture() {
        let args = build_axp_core_args("http://127.0.0.1:8788/", "B02");
        assert_eq!(
            args,
            vec![
                "bench-core",
                "--portal",
                "http://127.0.0.1:8788",
                "--fixture",
                "B02",
            ]
        );
    }

    #[test]
    fn parse_axp_core_summary_parses_ok_summary() {
        let raw = r#"{"fixture":"B01","ok":true,"nodes_observed":128,"matches":1,"actions":0,"detail":"{\"sku\":\"P-104\"}"}"#;
        let parsed = parse_axp_core_summary(raw).unwrap();
        assert_eq!(parsed.fixture, "B01");
        assert!(parsed.ok);
        assert_eq!(parsed.nodes_observed, 128);
        assert_eq!(parsed.matches, 1);
        assert_eq!(parsed.actions, 0);
        assert_eq!(parsed.detail, r#"{"sku":"P-104"}"#);
    }

    #[test]
    fn parse_axp_core_summary_uses_last_non_empty_line() {
        let raw = "diagnostic line\n{\"fixture\":\"B03\",\"ok\":false,\"nodes_observed\":4,\"matches\":0,\"actions\":1,\"detail\":\"boom\"}\n\n";
        let parsed = parse_axp_core_summary(raw).unwrap();
        assert_eq!(parsed.fixture, "B03");
        assert!(!parsed.ok);
        assert_eq!(parsed.detail, "boom");
    }

    #[test]
    fn parse_axp_core_summary_rejects_empty_and_invalid_json() {
        assert!(parse_axp_core_summary("   \n\t\n").is_err());
        assert!(parse_axp_core_summary("not-json").is_err());
    }
}
