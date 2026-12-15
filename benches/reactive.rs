use std::hint::black_box;

use fluxbench::prelude::*;
use fluxbench::{TrackingAllocator, bench, compare, synthetic};

#[global_allocator]
static GLOBAL: TrackingAllocator = TrackingAllocator;

use axp_bench::adapters::axp::{
    AxpReactiveSession, AxpServerHandle, CLICK_CAPABILITY, build_bench_runtime, step_inproc,
};
use axp_bench::adapters::mcp::{McpHttpClient, McpServerHandle};
use axp_bench::engine::{ClickResult, SquareEngine};
use axp_core::{CapabilitySet, RuntimeCapability, SessionOptions};
use axp_proto::{Capability, EnforcementTier};

#[bench(group = "reactive")]
fn direct_native(b: &mut Bencher) {
    let engine = SquareEngine::new(42);
    b.iter(|| {
        let t = engine.current_target();
        let res = engine.click(t.x, t.y);
        assert!(matches!(res, ClickResult::Hit { .. }));
        black_box(res)
    });
}

#[bench(group = "reactive")]
fn axp_inproc(b: &mut Bencher) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let runtime = build_bench_runtime(engine);
    let cap =
        RuntimeCapability::parse(&Capability(format!("tool:{CLICK_CAPABILITY}"))).expect("cap");
    let (session_id, cap_token) = runtime
        .open_session(
            None,
            EnforcementTier::DevNone,
            CapabilitySet::new(vec![cap]),
            SessionOptions {
                allow_in_process_providers: true,
                ..SessionOptions::default()
            },
        )
        .expect("open session");
    let cap_str = cap_token.expose();

    b.iter(|| {
        let reaction_ns = rt
            .block_on(step_inproc(&runtime, &session_id, cap_str))
            .expect("inproc step");
        black_box(reaction_ns)
    });
}

#[cfg(unix)]
#[bench(group = "reactive")]
fn axp_uds_rpc(b: &mut Bencher) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let handle = rt
        .block_on(AxpServerHandle::start_unix(engine))
        .expect("start unix server");
    let mut session = rt
        .block_on(AxpReactiveSession::connect(handle.client.clone(), false))
        .expect("connect unix session");

    b.iter(|| {
        let reaction_ns = rt.block_on(session.step_rpc()).expect("uds step");
        black_box(reaction_ns)
    });

    rt.block_on(handle.shutdown());
}

#[cfg(unix)]
#[bench(group = "reactive")]
fn axp_uds_sse(b: &mut Bencher) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let handle = rt
        .block_on(AxpServerHandle::start_unix(engine))
        .expect("start unix server");
    let mut session = rt
        .block_on(AxpReactiveSession::connect(handle.client.clone(), true))
        .expect("connect unix sse session");

    b.iter(|| {
        let reaction_ns = rt.block_on(session.step_sse()).expect("uds sse step");
        black_box(reaction_ns)
    });

    rt.block_on(handle.shutdown());
}

#[bench(group = "reactive")]
fn axp_tcp_rpc(b: &mut Bencher) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let handle = rt
        .block_on(AxpServerHandle::start_tcp(engine))
        .expect("start tcp server");
    let mut session = rt
        .block_on(AxpReactiveSession::connect(handle.client.clone(), false))
        .expect("connect tcp session");

    b.iter(|| {
        let reaction_ns = rt.block_on(session.step_rpc()).expect("tcp step");
        black_box(reaction_ns)
    });

    rt.block_on(handle.shutdown());
}

#[bench(group = "reactive")]
fn axp_tcp_sse(b: &mut Bencher) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let handle = rt
        .block_on(AxpServerHandle::start_tcp(engine))
        .expect("start tcp server");
    let mut session = rt
        .block_on(AxpReactiveSession::connect(handle.client.clone(), true))
        .expect("connect tcp sse session");

    b.iter(|| {
        let reaction_ns = rt.block_on(session.step_sse()).expect("tcp sse step");
        black_box(reaction_ns)
    });

    rt.block_on(handle.shutdown());
}

#[bench(group = "reactive")]
fn mcp_http(b: &mut Bencher) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let server = rt
        .block_on(McpServerHandle::start(engine))
        .expect("start mcp server");
    let mut client = rt
        .block_on(McpHttpClient::connect(server.addr))
        .expect("connect mcp client");

    b.iter(|| {
        let reaction_ns = rt.block_on(client.step_reactive()).expect("mcp step");
        black_box(reaction_ns)
    });

    rt.block_on(server.shutdown());
}

#[allow(dead_code)]
#[compare(
    id = "reactive_vs_native",
    title = "Reactive Square Cycle vs Direct Native Ceiling",
    benchmarks = ["direct_native", "axp_inproc", "axp_tcp_rpc", "mcp_http"],
    baseline = "direct_native",
    metric = "mean"
)]
struct ReactiveComparison;

#[allow(dead_code)]
#[synthetic(
    id = "axp_tcp_vs_mcp_speedup",
    formula = "mcp_http / axp_tcp_rpc",
    unit = "x"
)]
struct AxpVsMcpSpeedup;

fn main() {
    if let Err(e) = fluxbench::run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
