//! Browser benchmark harness (`R0`) for reproducible engine and runtime comparisons.
//!
//! Provides a resettable local supplier portal (`B01`-`B15`), pinned benchmark
//! manifests, Linux cgroup v2 and `smaps_rollup` accounting, paired-repetition
//! statistics, and environment probing.

pub mod adapters;
pub mod cgroup;
pub mod manifest;
pub mod portal;
pub mod runner;
pub mod stats;

pub use adapters::{
    AdapterError, AxpCoreAdapter, AxpCoreSummary, BoxFuture, BrowserAdapter, CdpAdapter,
    LifecycleTimings, TrialOutcome, TrialRequest, WireCounters, WsClient, WsEndpoint,
    build_axp_core_args, build_cdp_request, build_chrome_args, parse_axp_core_summary,
    parse_cdp_response, parse_devtools_ws_url, parse_target_ws_url, parse_ws_url,
};
pub use cgroup::{
    CgroupError, CpuStat, MemoryEvents, MemorySample, ProcessTreePss, SmapsRollup, TrialAccounting,
    TrialCgroup, discover_writable_cgroup_parent, integrate_mib_seconds, parse_cpu_stat,
    parse_memory_events, parse_memory_stat, parse_psi_some_avg10, parse_self_cgroup_v2,
    parse_smaps_rollup,
};
pub use manifest::{
    BaselineProbe, BaselineSpec, BaselineStatus, BrowserManifest, EnvProbeReport, EnvironmentMeta,
    FixtureSpec, ManifestError, RunPolicy, probe_environment,
};
pub use portal::{
    B01QueryRecord, B02ActionRecord, B02ActionRequest, B02Row, B03Submission, B04ActionRecord,
    B04ActionRequest, B05ReportRecord, B05ReportRequest, B06CommitRecord, B06CommitRequest,
    B06NavigateRequest, B07ClickRecord, B07ClickRequest, B08CanvasClickRecord,
    B08CanvasClickRequest, B08ResizeRequest, B09UploadRecord, B09UploadRequest,
    B09VerifyDownloadRequest, B10AckRecord, B10AckRequest, B11DraftRequest, B11HandoffRequest,
    B11SubmitRecord, B11SubmitRequest, B12OrderRequest, B12ReconcileRequest, B13_EXPECTED_SECRET,
    B13ReportRequest, B13SubmitRequest, B14ReportRequest, B15ReportRequest, CatalogRow,
    ExtendedFixturesState, FixtureVerdict, FixturesB13B15State, ImeEvent, OracleReport,
    PortalError, PortalState, ResetResponse, portal_router, serve_portal, sha256_hex,
};
pub use runner::{RunConfig, RunnerError, TrialRecord, run_browser_suite};
pub use stats::{
    ConfidenceInterval, SplitMix64, SummaryStats, bootstrap_ci, exclude_warmups, mean, median, p95,
    paired_bootstrap_ci, percentile, shuffle_paired, summarize, tasks_per_gib_hour,
};
