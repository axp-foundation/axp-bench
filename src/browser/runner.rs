//! Paired-repetition trial runner (`R0`) writing flat JSONL benchmark records.
//!
//! Starts the resettable supplier portal in-process on `127.0.0.1:0` (outside
//! the browser trial cgroup), shuffles trial order deterministically with
//! [`shuffle_paired`], resets and checks the independent oracle around each
//! trial, and streams one JSONL line per trial with immediate flush.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::adapters::types::{AdapterError, BrowserAdapter, TrialRequest};
use super::portal::{OracleReport, portal_router};
use super::stats::shuffle_paired;

/// Configuration for [`run_browser_suite`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunConfig {
    /// Baseline identifier recorded in each JSONL row.
    pub baseline: String,
    /// Fixture IDs to execute (for example `["B01", "B02", "B03"]`).
    pub fixtures: Vec<String>,
    /// Measured repetitions per fixture.
    pub repetitions: usize,
    /// Warmup repetitions per fixture (recorded with `warmup: true`).
    pub warmups: usize,
    /// Deterministic seed for portal state and paired trial shuffling.
    pub seed: u64,
    /// Viewport width in CSS pixels.
    pub viewport_width: u32,
    /// Viewport height in CSS pixels.
    pub viewport_height: u32,
    /// Fixed cgroup v2 `memory.max` cap in MiB.
    pub memory_cap_mib: u64,
    /// Optional explicit executable path overriding the adapter default.
    pub binary_path: Option<PathBuf>,
    /// Destination path for streaming JSONL trial records.
    pub out_path: PathBuf,
    /// Per-trial timeout in milliseconds.
    pub timeout_ms: u64,
    /// When true, fail closed if a trial does not run inside an isolated cgroup v2.
    pub require_cgroup: bool,
}

/// Flat JSONL trial record emitted by [`run_browser_suite`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialRecord {
    /// Baseline identifier.
    pub baseline: String,
    /// Fixture identifier (`B01`, `B02`, or `B03`).
    pub fixture: String,
    /// Deterministic run seed.
    pub seed: u64,
    /// Zero-based repetition index across `(warmups + repetitions)`.
    pub repetition: usize,
    /// True for warmup trials excluded from summary statistics.
    pub warmup: bool,
    /// True when the adapter completed cleanly and the portal oracle passed.
    pub passed: bool,
    /// True when the adapter supports this fixture.
    pub supported: bool,
    /// True when the browser process tree was attached to an isolated cgroup v2.
    pub cgroup_isolated: bool,
    /// Integrated memory-time in `MiB * seconds`.
    pub mib_seconds: f64,
    /// Peak observed memory in MiB.
    pub peak_mib: f64,
    /// Observed process-tree PSS in KiB.
    pub pss_kib: u64,
    /// Count of OOM or OOM-kill events observed.
    pub oom_events: u64,
    /// Total end-to-end trial duration in milliseconds.
    pub total_ms: f64,
    /// Cold-start duration in milliseconds.
    pub cold_start_ms: f64,
    /// Total control-channel wire bytes (sent + received).
    pub wire_bytes: u64,
    /// Optional error description when the trial did not pass cleanly.
    pub error: Option<String>,
}

/// Errors returned by [`run_browser_suite`].
#[derive(Debug)]
pub enum RunnerError {
    /// Filesystem I/O error creating output directory or writing JSONL.
    Io(std::io::Error),
    /// HTTP client error communicating with the local supplier portal.
    Http(reqwest::Error),
    /// JSON serialization error for a trial record.
    Json(serde_json::Error),
    /// Invalid runner configuration.
    Config(String),
    /// Unexpected portal HTTP status code.
    PortalStatus { endpoint: String, status: u16 },
    /// Trial ran without cgroup v2 isolation when `require_cgroup` was enabled.
    CgroupRequired { baseline: String, fixture: String },
}

impl fmt::Display for RunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "runner I/O error: {err}"),
            Self::Http(err) => write!(f, "runner HTTP error: {err}"),
            Self::Json(err) => write!(f, "runner JSON error: {err}"),
            Self::Config(msg) => write!(f, "invalid runner config: {msg}"),
            Self::PortalStatus { endpoint, status } => {
                write!(f, "portal {endpoint} returned unexpected HTTP {status}")
            }
            Self::CgroupRequired { baseline, fixture } => write!(
                f,
                "cgroup v2 isolation required for {baseline}/{fixture} but trial ran unisolated"
            ),
        }
    }
}

impl Error for RunnerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Http(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Config(_) | Self::PortalStatus { .. } | Self::CgroupRequired { .. } => None,
        }
    }
}

impl From<std::io::Error> for RunnerError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<reqwest::Error> for RunnerError {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err)
    }
}

impl From<serde_json::Error> for RunnerError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

#[derive(Debug, Clone)]
struct ScheduledTrial {
    fixture: String,
    repetition: usize,
    warmup: bool,
}

/// Runs the configured browser benchmark suite against an in-process supplier portal.
pub async fn run_browser_suite(
    cfg: &RunConfig,
    adapter: &dyn BrowserAdapter,
) -> Result<Vec<TrialRecord>, RunnerError> {
    if cfg.fixtures.is_empty() {
        return Err(RunnerError::Config(
            "fixtures list must not be empty".to_owned(),
        ));
    }
    if cfg.repetitions == 0 && cfg.warmups == 0 {
        return Err(RunnerError::Config(
            "repetitions + warmups must be > 0".to_owned(),
        ));
    }

    if let Some(parent) = cfg.out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let out_file = File::create(&cfg.out_path)?;
    let mut writer = BufWriter::new(out_file);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let base_url = format!("http://{addr}");
    let app = portal_router(cfg.seed);
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder().no_proxy().build()?;
    let total_iters = cfg.warmups.saturating_add(cfg.repetitions);
    let mut schedule = Vec::with_capacity(total_iters * cfg.fixtures.len());
    for rep in 0..total_iters {
        let warmup = rep < cfg.warmups;
        for fixture in &cfg.fixtures {
            schedule.push(ScheduledTrial {
                fixture: fixture.clone(),
                repetition: rep,
                warmup,
            });
        }
    }
    shuffle_paired(&mut schedule, cfg.seed);

    let mut records = Vec::with_capacity(schedule.len());
    let run_result = run_schedule(
        cfg,
        adapter,
        &client,
        &base_url,
        &schedule,
        &mut writer,
        &mut records,
    )
    .await;

    server_task.abort();
    let _ = server_task.await;
    run_result?;
    Ok(records)
}

async fn run_schedule(
    cfg: &RunConfig,
    adapter: &dyn BrowserAdapter,
    client: &reqwest::Client,
    base_url: &str,
    schedule: &[ScheduledTrial],
    writer: &mut BufWriter<File>,
    records: &mut Vec<TrialRecord>,
) -> Result<(), RunnerError> {
    for item in schedule {
        reset_portal(client, base_url).await?;

        let req = TrialRequest {
            baseline: cfg.baseline.clone(),
            fixture: item.fixture.clone(),
            portal_base_url: base_url.to_owned(),
            seed: cfg.seed,
            repetition: item.repetition,
            warmup: item.warmup,
            viewport_width: cfg.viewport_width,
            viewport_height: cfg.viewport_height,
            memory_cap_mib: cfg.memory_cap_mib,
            binary_path: cfg.binary_path.clone(),
            timeout_ms: cfg.timeout_ms,
        };

        let adapter_res = adapter.run_trial(&req).await;
        let oracle = fetch_oracle(client, base_url).await?;
        let verdict = oracle.verdicts.iter().find(|v| v.fixture == item.fixture);
        let oracle_passed = verdict.is_some_and(|v| v.passed);
        let oracle_reason = verdict.map(|v| v.reason.clone());

        let record = build_trial_record(cfg, item, adapter_res, oracle_passed, oracle_reason);
        let cgroup_isolated = record.cgroup_isolated;
        let line = serde_json::to_string(&record)?;
        writeln!(writer, "{line}")?;
        writer.flush()?;
        records.push(record);

        if cfg.require_cgroup && !cgroup_isolated {
            return Err(RunnerError::CgroupRequired {
                baseline: cfg.baseline.clone(),
                fixture: item.fixture.clone(),
            });
        }
    }
    Ok(())
}

async fn reset_portal(client: &reqwest::Client, base_url: &str) -> Result<(), RunnerError> {
    let endpoint = format!("{base_url}/__reset");
    let resp = client.post(&endpoint).send().await?;
    if !resp.status().is_success() {
        return Err(RunnerError::PortalStatus {
            endpoint,
            status: resp.status().as_u16(),
        });
    }
    Ok(())
}

async fn fetch_oracle(
    client: &reqwest::Client,
    base_url: &str,
) -> Result<OracleReport, RunnerError> {
    let endpoint = format!("{base_url}/__oracle");
    let resp = client.get(&endpoint).send().await?;
    if !resp.status().is_success() {
        return Err(RunnerError::PortalStatus {
            endpoint,
            status: resp.status().as_u16(),
        });
    }
    Ok(resp.json::<OracleReport>().await?)
}

fn build_trial_record(
    cfg: &RunConfig,
    item: &ScheduledTrial,
    adapter_res: Result<super::adapters::types::TrialOutcome, AdapterError>,
    oracle_passed: bool,
    oracle_reason: Option<String>,
) -> TrialRecord {
    match adapter_res {
        Ok(outcome) => {
            let cgroup_ok = !cfg.require_cgroup || outcome.cgroup_isolated;
            let passed = outcome.supported && outcome.error.is_none() && oracle_passed && cgroup_ok;
            let error = outcome.error.or_else(|| {
                if !cgroup_ok {
                    Some("cgroup v2 isolation required but trial ran unisolated".to_owned())
                } else if !passed {
                    oracle_reason
                } else {
                    None
                }
            });
            TrialRecord {
                baseline: cfg.baseline.clone(),
                fixture: item.fixture.clone(),
                seed: cfg.seed,
                repetition: item.repetition,
                warmup: item.warmup,
                passed,
                supported: outcome.supported,
                cgroup_isolated: outcome.cgroup_isolated,
                mib_seconds: outcome.mib_seconds,
                peak_mib: outcome.peak_mib,
                pss_kib: outcome.pss_kib,
                oom_events: outcome.oom_events,
                total_ms: outcome.timings.total_ms,
                cold_start_ms: outcome.timings.cold_start_ms,
                wire_bytes: outcome.wire.total(),
                error,
            }
        }
        Err(AdapterError::Unsupported(reason)) => TrialRecord {
            baseline: cfg.baseline.clone(),
            fixture: item.fixture.clone(),
            seed: cfg.seed,
            repetition: item.repetition,
            warmup: item.warmup,
            passed: false,
            supported: false,
            cgroup_isolated: false,
            mib_seconds: 0.0,
            peak_mib: 0.0,
            pss_kib: 0,
            oom_events: 0,
            total_ms: 0.0,
            cold_start_ms: 0.0,
            wire_bytes: 0,
            error: Some(reason),
        },
        Err(err) => TrialRecord {
            baseline: cfg.baseline.clone(),
            fixture: item.fixture.clone(),
            seed: cfg.seed,
            repetition: item.repetition,
            warmup: item.warmup,
            passed: false,
            supported: true,
            cgroup_isolated: false,
            mib_seconds: 0.0,
            peak_mib: 0.0,
            pss_kib: 0,
            oom_events: 0,
            total_ms: 0.0,
            cold_start_ms: 0.0,
            wire_bytes: 0,
            error: Some(err.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::adapters::types::{
        BoxFuture, LifecycleTimings, TrialOutcome, WireCounters,
    };
    use crate::browser::portal::{
        B01_TARGET_SKU, B02_TARGET_RECORD_ID, B02ActionRequest, B03_EXPECTED_ENGLISH,
        B03_EXPECTED_MALAY, B03Submission, ImeEvent,
    };
    use tempfile::TempDir;

    struct MockPortalAdapter;

    impl BrowserAdapter for MockPortalAdapter {
        fn id(&self) -> &str {
            "mock-adapter"
        }

        fn run_trial<'a>(
            &'a self,
            req: &'a TrialRequest,
        ) -> BoxFuture<'a, Result<TrialOutcome, AdapterError>> {
            Box::pin(async move {
                let client = reqwest::Client::builder().no_proxy().build()?;
                let base = &req.portal_base_url;
                match req.fixture.as_str() {
                    "B01" => {
                        let resp = client
                            .get(format!("{base}/b01/row/{B01_TARGET_SKU}"))
                            .send()
                            .await?;
                        assert!(resp.status().is_success());
                    }
                    "B02" => {
                        let reorder: serde_json::Value = client
                            .post(format!("{base}/b02/reorder"))
                            .send()
                            .await?
                            .json()
                            .await?;
                        let rows = reorder["rows"].as_array().unwrap();
                        let target = rows
                            .iter()
                            .find(|r| r["record_id"] == B02_TARGET_RECORD_ID)
                            .unwrap();
                        let body = B02ActionRequest {
                            record_id: B02_TARGET_RECORD_ID.to_owned(),
                            revision_token: target["revision_token"].as_str().unwrap().to_owned(),
                        };
                        let resp = client
                            .post(format!("{base}/b02/action"))
                            .json(&body)
                            .send()
                            .await?;
                        assert!(resp.status().is_success());
                    }
                    "B03" => {
                        let body = B03Submission {
                            supplier_name: B03_EXPECTED_MALAY.to_owned(),
                            notes: B03_EXPECTED_ENGLISH.to_owned(),
                            locale: "ms-MY".to_owned(),
                            events: vec![
                                ImeEvent {
                                    event_type: "compositionstart".to_owned(),
                                    data: "P".to_owned(),
                                    seq: 1,
                                },
                                ImeEvent {
                                    event_type: "compositionupdate".to_owned(),
                                    data: "Pembekal".to_owned(),
                                    seq: 2,
                                },
                                ImeEvent {
                                    event_type: "compositionend".to_owned(),
                                    data: B03_EXPECTED_MALAY.to_owned(),
                                    seq: 3,
                                },
                                ImeEvent {
                                    event_type: "input".to_owned(),
                                    data: B03_EXPECTED_MALAY.to_owned(),
                                    seq: 4,
                                },
                            ],
                            cancelled: false,
                        };
                        let resp = client
                            .post(format!("{base}/b03/submit"))
                            .json(&body)
                            .send()
                            .await?;
                        assert!(resp.status().is_success());
                    }
                    other => {
                        return Err(AdapterError::Unsupported(format!(
                            "unknown fixture {other}"
                        )));
                    }
                }
                Ok(TrialOutcome {
                    supported: true,
                    cgroup_isolated: false,
                    timings: LifecycleTimings {
                        cold_start_ms: 5.0,
                        nav_to_ready_ms: 2.0,
                        action_ms: 1.0,
                        total_ms: 8.0,
                    },
                    wire: WireCounters {
                        wire_bytes_sent: 128,
                        wire_bytes_received: 256,
                    },
                    mib_seconds: 0.25,
                    peak_mib: 32.0,
                    pss_kib: 32_768,
                    oom_events: 0,
                    error: None,
                })
            })
        }
    }

    #[tokio::test]
    async fn run_browser_suite_executes_all_fixtures_and_writes_jsonl() {
        let tmp = TempDir::new().unwrap();
        let out_path = tmp.path().join("results").join("trials.jsonl");
        let cfg = RunConfig {
            baseline: "mock-adapter".to_owned(),
            fixtures: vec!["B01".to_owned(), "B02".to_owned(), "B03".to_owned()],
            repetitions: 1,
            warmups: 1,
            seed: 42,
            viewport_width: 1280,
            viewport_height: 720,
            memory_cap_mib: 2048,
            binary_path: None,
            out_path: out_path.clone(),
            timeout_ms: 5_000,
            require_cgroup: false,
        };

        let records = run_browser_suite(&cfg, &MockPortalAdapter).await.unwrap();
        assert_eq!(records.len(), 6);
        assert!(
            records
                .iter()
                .all(|r| r.passed && r.supported && r.error.is_none())
        );
        assert_eq!(records.iter().filter(|r| r.warmup).count(), 3);
        assert_eq!(records.iter().filter(|r| !r.warmup).count(), 3);

        let raw = fs::read_to_string(&out_path).unwrap();
        let parsed: Vec<TrialRecord> = raw
            .lines()
            .map(|line| serde_json::from_str::<TrialRecord>(line).unwrap())
            .collect();
        assert_eq!(parsed, records);
    }

    #[tokio::test]
    async fn run_browser_suite_fails_closed_when_require_cgroup_unmet() {
        let tmp = TempDir::new().unwrap();
        let out_path = tmp.path().join("results").join("cgroup_fail.jsonl");
        let cfg = RunConfig {
            baseline: "mock-adapter".to_owned(),
            fixtures: vec!["B01".to_owned()],
            repetitions: 1,
            warmups: 0,
            seed: 42,
            viewport_width: 1280,
            viewport_height: 720,
            memory_cap_mib: 2048,
            binary_path: None,
            out_path: out_path.clone(),
            timeout_ms: 5_000,
            require_cgroup: true,
        };

        let err = run_browser_suite(&cfg, &MockPortalAdapter)
            .await
            .unwrap_err();
        assert!(matches!(err, RunnerError::CgroupRequired { .. }));

        let raw = fs::read_to_string(&out_path).unwrap();
        let records: Vec<TrialRecord> = raw
            .lines()
            .map(|line| serde_json::from_str::<TrialRecord>(line).unwrap())
            .collect();
        assert_eq!(records.len(), 1);
        assert!(!records[0].passed);
        assert!(!records[0].cgroup_isolated);
        assert!(records[0].error.is_some());
    }
}
