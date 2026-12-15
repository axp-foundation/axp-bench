use std::hint::black_box;

use fluxbench::prelude::*;
use fluxbench::{TrackingAllocator, bench, compare, synthetic};

#[global_allocator]
static GLOBAL: TrackingAllocator = TrackingAllocator;

use axp_bench::adapters::axp::{
    AxpReactiveSession, AxpServerHandle, build_catalog_runtime, open_bench_session_with_caps,
};
use axp_bench::adapters::mcp::{McpHttpClient, McpServerHandle};
use axp_bench::engine::SquareEngine;
use axp_proto::{Capability, IndexRequest};

#[bench(group = "discovery", args = [2, 50, 200])]
fn axp_index(b: &mut Bencher, num_tools: usize) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let runtime = build_catalog_runtime(num_tools);
    let handle = rt
        .block_on(AxpServerHandle::start_tcp_runtime(runtime))
        .expect("start tcp server");
    let caps: Vec<Capability> = (0..num_tools)
        .map(|i| Capability(format!("tool:tool_{i:03}")))
        .collect();
    let (session_id, cap_token) = rt
        .block_on(open_bench_session_with_caps(&handle.client, caps))
        .expect("open session");

    b.iter(|| {
        let resp = rt
            .block_on(handle.client.index(&IndexRequest {
                session_id: session_id.clone(),
                cap_token: cap_token.clone(),
                namespace: None,
                query: None,
                limit: Some(num_tools + 16),
                cursor: None,
            }))
            .expect("axp.index");
        assert!(resp.entries.len() >= num_tools);
        black_box(resp)
    });

    rt.block_on(handle.shutdown());
}

#[bench(group = "discovery", args = [2, 50, 200])]
fn mcp_tools_list(b: &mut Bencher, num_tools: usize) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let server = rt
        .block_on(McpServerHandle::start_with_tools(engine, num_tools))
        .expect("start mcp server");
    let mut client = rt
        .block_on(McpHttpClient::connect(server.addr))
        .expect("connect mcp client");

    b.iter(|| {
        let resp = rt.block_on(client.tools_list()).expect("tools/list");
        black_box(resp)
    });

    rt.block_on(server.shutdown());
}

#[bench(group = "concurrent", args = [1, 4, 16])]
fn axp_concurrent_sessions(b: &mut Bencher, sessions: u32) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let engine = SquareEngine::new(42);
    let handle = rt
        .block_on(AxpServerHandle::start_tcp(engine))
        .expect("start tcp server");

    let mut conns = Vec::with_capacity(sessions as usize);
    for _ in 0..sessions {
        let s = rt
            .block_on(AxpReactiveSession::connect(handle.client.clone(), false))
            .expect("connect session");
        conns.push(s);
    }

    b.iter(|| {
        rt.block_on(async {
            let mut set = tokio::task::JoinSet::new();
            for s in &conns {
                let client = s.client.clone();
                let sid = s.session_id.clone();
                let tok = s.cap_token.clone();
                set.spawn(async move {
                    let resp = client
                        .index(&IndexRequest {
                            session_id: sid,
                            cap_token: tok,
                            namespace: None,
                            query: None,
                            limit: None,
                            cursor: None,
                        })
                        .await
                        .expect("concurrent axp.index");
                    resp.entries.len()
                });
            }
            let mut total = 0usize;
            while let Some(res) = set.join_next().await {
                total += res.expect("join task");
            }
            black_box(total)
        });
    });

    rt.block_on(handle.shutdown());
}

#[allow(dead_code)]
#[compare(
    id = "discovery_comparison",
    title = "Discovery: axp.index vs MCP tools/list",
    benchmarks = ["axp_index", "mcp_tools_list"],
    baseline = "mcp_tools_list",
    metric = "mean"
)]
struct DiscoveryComparison;

#[allow(dead_code)]
#[synthetic(
    id = "discovery_speedup",
    formula = "mcp_tools_list / axp_index",
    unit = "x"
)]
struct DiscoverySpeedup;

fn main() {
    if let Err(e) = fluxbench::run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
