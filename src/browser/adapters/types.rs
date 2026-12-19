//! Shared adapter types, timing/wire counters, and the `BrowserAdapter` trait.

use std::error::Error;
use std::fmt;
use std::fs;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

use crate::browser::cgroup::{CgroupError, TrialCgroup, parse_smaps_rollup};

/// Boxed `Send` future used by [`BrowserAdapter`] without requiring `async-trait`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors returned by browser benchmark adapters.
#[derive(Debug)]
pub enum AdapterError {
    /// Underlying filesystem or process I/O error.
    Io(std::io::Error),
    /// HTTP client error while talking to the portal or DevTools endpoint.
    Http(reqwest::Error),
    /// JSON serialization or deserialization error.
    Json(serde_json::Error),
    /// Linux cgroup v2 or `/proc` accounting error.
    Cgroup(CgroupError),
    /// CDP or WebSocket wire protocol error.
    Protocol(String),
    /// Timed out waiting for a browser startup or page condition.
    Timeout(String),
    /// Requested baseline or fixture is not supported by this adapter.
    Unsupported(String),
    /// Failed to spawn or manage the browser subprocess.
    Spawn(String),
    /// Error object returned directly by Chrome DevTools Protocol.
    CdpRemote {
        /// CDP JSON-RPC error code.
        code: i64,
        /// CDP JSON-RPC error message.
        message: String,
    },
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "adapter I/O error: {err}"),
            Self::Http(err) => write!(f, "adapter HTTP error: {err}"),
            Self::Json(err) => write!(f, "adapter JSON error: {err}"),
            Self::Cgroup(err) => write!(f, "adapter cgroup error: {err}"),
            Self::Protocol(msg) => write!(f, "adapter protocol error: {msg}"),
            Self::Timeout(msg) => write!(f, "adapter timeout: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported: {msg}"),
            Self::Spawn(msg) => write!(f, "failed to launch browser: {msg}"),
            Self::CdpRemote { code, message } => {
                write!(f, "CDP error {code}: {message}")
            }
        }
    }
}

impl Error for AdapterError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Http(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Cgroup(err) => Some(err),
            Self::Protocol(_)
            | Self::Timeout(_)
            | Self::Unsupported(_)
            | Self::Spawn(_)
            | Self::CdpRemote { .. } => None,
        }
    }
}

impl From<std::io::Error> for AdapterError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<reqwest::Error> for AdapterError {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err)
    }
}

impl From<serde_json::Error> for AdapterError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

impl From<CgroupError> for AdapterError {
    fn from(err: CgroupError) -> Self {
        Self::Cgroup(err)
    }
}

/// Parameters passed to [`BrowserAdapter::run_trial`] for one fixture run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialRequest {
    /// Baseline identifier from the benchmark manifest.
    pub baseline: String,
    /// Fixture identifier (`B01`, `B02`, or `B03`).
    pub fixture: String,
    /// Base URL of the running local supplier portal (for example `http://127.0.0.1:12345`).
    pub portal_base_url: String,
    /// Deterministic seed for this run.
    pub seed: u64,
    /// Zero-based repetition index within the run.
    pub repetition: usize,
    /// True if this trial is a warmup iteration.
    pub warmup: bool,
    /// Viewport width in CSS pixels.
    pub viewport_width: u32,
    /// Viewport height in CSS pixels.
    pub viewport_height: u32,
    /// Fixed cgroup v2 `memory.max` cap in MiB.
    pub memory_cap_mib: u64,
    /// Optional explicit binary path overriding the adapter default.
    pub binary_path: Option<PathBuf>,
    /// Maximum trial duration in milliseconds.
    pub timeout_ms: u64,
}

/// Lifecycle latency breakdown for a single browser trial.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct LifecycleTimings {
    /// Milliseconds from spawning the browser process to DevTools readiness.
    pub cold_start_ms: f64,
    /// Milliseconds from issuing navigation to page readiness.
    pub nav_to_ready_ms: f64,
    /// Milliseconds spent executing the fixture interaction.
    pub action_ms: f64,
    /// Total end-to-end trial duration in milliseconds.
    pub total_ms: f64,
}

/// Wire byte counters observed across the browser control channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireCounters {
    /// Total bytes sent to the browser control channel.
    pub wire_bytes_sent: u64,
    /// Total bytes received from the browser control channel.
    pub wire_bytes_received: u64,
}

impl WireCounters {
    /// Returns the sum of sent and received wire bytes.
    pub fn total(&self) -> u64 {
        self.wire_bytes_sent
            .saturating_add(self.wire_bytes_received)
    }
}

/// Result produced by a [`BrowserAdapter`] for one trial before oracle verification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialOutcome {
    /// True when the adapter supports executing the requested fixture.
    pub supported: bool,
    /// True when the browser process tree was attached to an isolated trial cgroup v2.
    pub cgroup_isolated: bool,
    /// Lifecycle latency breakdown.
    pub timings: LifecycleTimings,
    /// Control-channel byte counters.
    pub wire: WireCounters,
    /// Integrated memory-time in `MiB * seconds` (0.0 when unavailable).
    pub mib_seconds: f64,
    /// Peak observed memory in MiB (from cgroup when isolated, otherwise PSS).
    pub peak_mib: f64,
    /// Observed process-tree PSS in KiB.
    pub pss_kib: u64,
    /// Count of OOM or OOM-kill events observed inside the trial cgroup.
    pub oom_events: u64,
    /// Optional error message if the adapter failed mid-trial.
    pub error: Option<String>,
}

/// Common interface implemented by browser and runtime benchmark adapters.
pub trait BrowserAdapter: Send + Sync {
    /// Returns the baseline identifier owned by this adapter.
    fn id(&self) -> &str;

    /// Executes one trial against `req.portal_base_url`.
    fn run_trial<'a>(
        &'a self,
        req: &'a TrialRequest,
    ) -> BoxFuture<'a, Result<TrialOutcome, AdapterError>>;
}

/// Records one memory snapshot from the trial cgroup or `/proc/<pid>/smaps_rollup`.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_memory_snapshot(
    cgroup: Option<&TrialCgroup>,
    cgroup_isolated: bool,
    pid: Option<u32>,
    timestamp_ms: u64,
    samples: &mut Vec<(u64, u64)>,
    peak_bytes: &mut u64,
    pss_kib: &mut u64,
    oom_events: &mut u64,
) {
    if cgroup_isolated && let Some(cg) = cgroup {
        if let Ok(sample) = cg.sample(timestamp_ms) {
            samples.push((timestamp_ms, sample.current_bytes));
            *peak_bytes = (*peak_bytes)
                .max(sample.peak_bytes)
                .max(sample.current_bytes);
            *oom_events =
                (*oom_events).max(sample.events.oom.saturating_add(sample.events.oom_kill));
        }
        if let Ok(tree) = cg.sample_process_tree_pss() {
            *pss_kib = (*pss_kib).max(tree.total_pss_kib);
        }
        return;
    }

    if let Some(p) = pid
        && let Ok(content) = fs::read_to_string(format!("/proc/{p}/smaps_rollup"))
        && let Ok(rollup) = parse_smaps_rollup(&content)
    {
        *pss_kib = (*pss_kib).max(rollup.pss_kib);
        let pss_bytes = rollup.pss_kib.saturating_mul(1024);
        samples.push((timestamp_ms, pss_bytes));
        *peak_bytes = (*peak_bytes).max(pss_bytes);
    }
}
