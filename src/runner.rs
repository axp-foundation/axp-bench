use std::time::{Duration, Instant};

use axp_core::{CapabilitySet, RuntimeCapability, SessionOptions};
use axp_proto::{Capability, EnforcementTier};
use serde::{Deserialize, Serialize};

use crate::adapters::axp::{
    AxpReactiveSession, AxpServerHandle, CLICK_CAPABILITY, build_bench_runtime, step_inproc,
};
use crate::adapters::mcp::{McpHttpClient, McpServerHandle};
use crate::engine::{ClickResult, SquareEngine, Stats};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchMode {
    Native,
    AxpInproc,
    AxpUds,
    AxpUdsSse,
    AxpTcp,
    AxpTcpSse,
    McpHttp,
    All,
}

impl BenchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::AxpInproc => "axp-inproc",
            Self::AxpUds => "axp-uds",
            Self::AxpUdsSse => "axp-uds-sse",
            Self::AxpTcp => "axp-tcp",
            Self::AxpTcpSse => "axp-tcp-sse",
            Self::McpHttp => "mcp-http",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReactiveConfig {
    pub mode: BenchMode,
    pub duration_secs: u64,
    pub warmup_hits: usize,
    pub runs: usize,
    pub seed: u64,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReactiveReport {
    pub mode: String,
    pub duration_secs: u64,
    pub hits: usize,
    pub misses: u64,
    pub actions_per_60s: f64,
    pub stats: Stats,
}

pub async fn run_reactive(
    cfg: &ReactiveConfig,
) -> Result<Vec<ReactiveReport>, Box<dyn std::error::Error + Send + Sync>> {
    let modes: Vec<BenchMode> = match cfg.mode {
        BenchMode::All => {
            #[cfg(unix)]
            {
                vec![
                    BenchMode::Native,
                    BenchMode::AxpInproc,
                    BenchMode::AxpUds,
                    BenchMode::AxpUdsSse,
                    BenchMode::AxpTcp,
                    BenchMode::AxpTcpSse,
                    BenchMode::McpHttp,
                ]
            }
            #[cfg(not(unix))]
            {
                vec![
                    BenchMode::Native,
                    BenchMode::AxpInproc,
                    BenchMode::AxpTcp,
                    BenchMode::AxpTcpSse,
                    BenchMode::McpHttp,
                ]
            }
        }
        other => vec![other],
    };

    let mut reports = Vec::with_capacity(modes.len());
    for mode in modes {
        let mut all_samples = Vec::new();
        let mut total_misses = 0u64;
        for run_idx in 0..cfg.runs.max(1) {
            let seed = cfg.seed.wrapping_add(run_idx as u64);
            let (samples, misses) =
                run_single_mode(mode, cfg.duration_secs, cfg.warmup_hits, seed).await?;
            all_samples.extend(samples);
            total_misses = total_misses.saturating_add(misses);
        }
        let total_duration_secs = cfg
            .duration_secs
            .saturating_mul(cfg.runs.max(1) as u64)
            .max(1);
        let hits = all_samples.len();
        let actions_per_60s = (hits as f64) * (60.0 / total_duration_secs as f64);
        let stats = Stats::from_nanos(all_samples);
        reports.push(ReactiveReport {
            mode: mode.as_str().to_string(),
            duration_secs: total_duration_secs,
            hits,
            misses: total_misses,
            actions_per_60s,
            stats,
        });
    }

    if cfg.json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        print_table(&reports);
    }

    Ok(reports)
}

async fn run_single_mode(
    mode: BenchMode,
    duration_secs: u64,
    warmup_hits: usize,
    seed: u64,
) -> Result<(Vec<u64>, u64), Box<dyn std::error::Error + Send + Sync>> {
    let window = Duration::from_secs(duration_secs.max(1));
    let engine = SquareEngine::new(seed);

    match mode {
        BenchMode::Native => {
            for _ in 0..warmup_hits {
                let t = engine.current_target();
                let _ = engine.click(t.x, t.y);
            }
            let start = Instant::now();
            let mut samples = Vec::new();
            while start.elapsed() < window {
                let t = engine.current_target();
                if let ClickResult::Hit { reaction_ns, .. } = engine.click(t.x, t.y) {
                    samples.push(reaction_ns);
                }
            }
            let (_, misses) = engine.counts();
            Ok((samples, misses))
        }
        BenchMode::AxpInproc => {
            let runtime = build_bench_runtime(engine.clone());
            let cap = RuntimeCapability::parse(&Capability(format!("tool:{CLICK_CAPABILITY}")))?;
            let (session_id, cap_token) = runtime.open_session(
                None,
                EnforcementTier::DevNone,
                CapabilitySet::new(vec![cap]),
                SessionOptions {
                    allow_in_process_providers: true,
                    ..SessionOptions::default()
                },
            )?;
            let cap_str = cap_token.expose();
            for _ in 0..warmup_hits {
                let _ = step_inproc(&runtime, &session_id, cap_str).await?;
            }
            let start = Instant::now();
            let mut samples = Vec::new();
            while start.elapsed() < window {
                samples.push(step_inproc(&runtime, &session_id, cap_str).await?);
            }
            let (_, misses) = engine.counts();
            Ok((samples, misses))
        }
        BenchMode::AxpUds => {
            #[cfg(unix)]
            {
                let handle = AxpServerHandle::start_unix(engine.clone()).await?;
                let mut session = AxpReactiveSession::connect(handle.client.clone(), false).await?;
                for _ in 0..warmup_hits {
                    let _ = session.step_rpc().await?;
                }
                let start = Instant::now();
                let mut samples = Vec::new();
                while start.elapsed() < window {
                    samples.push(session.step_rpc().await?);
                }
                let (_, misses) = engine.counts();
                handle.shutdown().await;
                Ok((samples, misses))
            }
            #[cfg(not(unix))]
            {
                Err("axp-uds is only supported on Unix".into())
            }
        }
        BenchMode::AxpUdsSse => {
            #[cfg(unix)]
            {
                let handle = AxpServerHandle::start_unix(engine.clone()).await?;
                let mut session = AxpReactiveSession::connect(handle.client.clone(), true).await?;
                for _ in 0..warmup_hits {
                    let _ = session.step_sse().await?;
                }
                let start = Instant::now();
                let mut samples = Vec::new();
                while start.elapsed() < window {
                    samples.push(session.step_sse().await?);
                }
                let (_, misses) = engine.counts();
                handle.shutdown().await;
                Ok((samples, misses))
            }
            #[cfg(not(unix))]
            {
                Err("axp-uds-sse is only supported on Unix".into())
            }
        }
        BenchMode::AxpTcp => {
            let handle = AxpServerHandle::start_tcp(engine.clone()).await?;
            let mut session = AxpReactiveSession::connect(handle.client.clone(), false).await?;
            for _ in 0..warmup_hits {
                let _ = session.step_rpc().await?;
            }
            let start = Instant::now();
            let mut samples = Vec::new();
            while start.elapsed() < window {
                samples.push(session.step_rpc().await?);
            }
            let (_, misses) = engine.counts();
            handle.shutdown().await;
            Ok((samples, misses))
        }
        BenchMode::AxpTcpSse => {
            let handle = AxpServerHandle::start_tcp(engine.clone()).await?;
            let mut session = AxpReactiveSession::connect(handle.client.clone(), true).await?;
            for _ in 0..warmup_hits {
                let _ = session.step_sse().await?;
            }
            let start = Instant::now();
            let mut samples = Vec::new();
            while start.elapsed() < window {
                samples.push(session.step_sse().await?);
            }
            let (_, misses) = engine.counts();
            handle.shutdown().await;
            Ok((samples, misses))
        }
        BenchMode::McpHttp => {
            let server = McpServerHandle::start(engine.clone()).await?;
            let mut client = McpHttpClient::connect(server.addr).await?;
            for _ in 0..warmup_hits {
                let _ = client.step_reactive().await?;
            }
            let start = Instant::now();
            let mut samples = Vec::new();
            while start.elapsed() < window {
                samples.push(client.step_reactive().await?);
            }
            let (_, misses) = engine.counts();
            server.shutdown().await;
            Ok((samples, misses))
        }
        BenchMode::All => unreachable!(),
    }
}

fn print_table(reports: &[ReactiveReport]) {
    println!(
        "{:<14} {:>10} {:>12} {:>10} {:>10} {:>10} {:>10} {:>8}",
        "Mode", "Hits", "Actions/60s", "Mean(ms)", "p50(ms)", "p95(ms)", "p99(ms)", "Misses"
    );
    println!("{}", "-".repeat(92));
    for r in reports {
        println!(
            "{:<14} {:>10} {:>12.1} {:>10.4} {:>10.4} {:>10.4} {:>10.4} {:>8}",
            r.mode,
            r.hits,
            r.actions_per_60s,
            r.stats.mean_ms,
            r.stats.p50_ms,
            r.stats.p95_ms,
            r.stats.p99_ms,
            r.misses
        );
    }
    println!();
    println!("Reported reference baselines (external visual CU / Skydive):");
    println!("  Old CU:          12.0 actions/60s,   4700.0 ms mean");
    println!("  Skydive Default: 210.0 actions/60s,   276.0 ms mean");
    println!("  Skydive Fastest: 322.0 actions/60s,   178.0 ms mean");
}
