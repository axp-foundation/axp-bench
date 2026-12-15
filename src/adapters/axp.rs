use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axp_client::{Client, StateSubscription};
use axp_core::{AxpRuntime, InProcessOutput, InProcessProvider, StateProvider};
use axp_proto::{
    Capability, EnforcementTier, JobPayload, JobStartRequest, JobStatusProto, SessionId,
    SessionOpenRequest, StateEntry, StateReadRequest, StateSubscribeRequest, StateSummary,
};
use axp_transport::{
    AppState, DefaultWorkspace, ServerPolicy, serve_unix_with_shutdown, serve_with_shutdown,
};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::sync::oneshot;

use crate::engine::{ClickResult, SquareEngine, TargetView};

pub const TARGET_STATE_URI: &str = "square://target";
pub const CLICK_CAPABILITY: &str = "click_square";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickOutput {
    pub hit: bool,
    pub seq: u64,
    pub reaction_ns: u64,
    pub next: Option<TargetView>,
}

pub struct SquareStateProvider {
    engine: SquareEngine,
}

impl SquareStateProvider {
    pub fn new(engine: SquareEngine) -> Self {
        Self { engine }
    }
}

impl StateProvider for SquareStateProvider {
    fn list(&self, prefix: Option<&str>) -> Vec<StateSummary> {
        if let Some(p) = prefix {
            if !TARGET_STATE_URI.starts_with(p) {
                return Vec::new();
            }
        }
        let target = self.engine.current_target();
        vec![StateSummary {
            uri: TARGET_STATE_URI.to_string(),
            content_type: "application/json".to_string(),
            revision: target.seq,
        }]
    }

    fn read(&self, uri: &str) -> Option<StateEntry> {
        if uri != TARGET_STATE_URI {
            return None;
        }
        let target = self.engine.current_target();
        let value = serde_json::to_value(TargetView::from(target)).ok()?;
        Some(StateEntry {
            uri: TARGET_STATE_URI.to_string(),
            content_type: "application/json".to_string(),
            revision: target.seq,
            value,
        })
    }
}

pub fn build_square_provider(engine: SquareEngine) -> axp_core::Result<InProcessProvider> {
    InProcessProvider::builder("square_bench")
        .capability(
            CLICK_CAPABILITY,
            "Click a square on the 16x16 reactive target grid",
            "click_square(x: u8, y: u8) -> ClickOutput",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "x": { "type": "integer", "minimum": 0, "maximum": 15 },
                    "y": { "type": "integer", "minimum": 0, "maximum": 15 }
                },
                "required": ["x", "y"]
            }),
            move |params, _ctx| {
                let engine = engine.clone();
                Box::pin(async move {
                    let x = params
                        .get("x")
                        .and_then(|v| v.as_u64())
                        .and_then(|v| u8::try_from(v).ok())
                        .unwrap_or(u8::MAX);
                    let y = params
                        .get("y")
                        .and_then(|v| v.as_u64())
                        .and_then(|v| u8::try_from(v).ok())
                        .unwrap_or(u8::MAX);

                    let out = match engine.click(x, y) {
                        ClickResult::Hit {
                            seq,
                            reaction_ns,
                            next,
                        } => ClickOutput {
                            hit: true,
                            seq,
                            reaction_ns,
                            next: Some(TargetView::from(next)),
                        },
                        ClickResult::Miss { expected_seq, .. } => ClickOutput {
                            hit: false,
                            seq: expected_seq,
                            reaction_ns: 0,
                            next: None,
                        },
                    };
                    InProcessOutput::json(&out)
                })
            },
        )
        .build()
}

pub fn build_bench_runtime(engine: SquareEngine) -> AxpRuntime {
    let runtime = AxpRuntime::new();
    let state_provider = Arc::new(SquareStateProvider::new(engine.clone()));
    runtime.state().register_provider("square", state_provider);

    let state_for_hook = runtime.state().clone();
    engine.set_on_change(Arc::new(move |target| {
        state_for_hook.notify_changed(TARGET_STATE_URI, "application/json", target.seq);
    }));

    let provider = Arc::new(build_square_provider(engine).expect("square provider"));
    runtime
        .register_provider(provider)
        .expect("register square provider");
    runtime
}

pub fn build_catalog_provider(num_tools: usize) -> axp_core::Result<InProcessProvider> {
    let mut builder = InProcessProvider::builder("catalog_bench");
    for i in 0..num_tools {
        let name = format!("tool_{i:03}");
        let desc = format!("Execute catalog operation {i} with validated parameters");
        let sig = format!(
            "tool_{i:03}(target: string, count: integer, dry_run: bool, mode: string) -> Result"
        );
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "target": { "type": "string", "description": "Target resource identifier" },
                "count": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Number of items to process" },
                "dry_run": { "type": "boolean", "description": "Validate without mutating state" },
                "mode": { "type": "string", "enum": ["fast", "safe", "strict"], "description": "Execution mode" }
            },
            "required": ["target", "count"]
        });
        builder = builder.capability(&name, &desc, &sig, schema, move |_params, _ctx| {
            Box::pin(
                async move { InProcessOutput::json(&serde_json::json!({ "ok": true, "tool": i })) },
            )
        });
    }
    builder.build()
}

pub fn build_catalog_runtime(num_tools: usize) -> AxpRuntime {
    let runtime = AxpRuntime::new();
    let provider = Arc::new(build_catalog_provider(num_tools).expect("catalog provider"));
    runtime
        .register_provider(provider)
        .expect("register catalog provider");
    runtime
}

pub fn build_bench_runtime_with_catalog(engine: SquareEngine, num_tools: usize) -> AxpRuntime {
    let runtime = build_bench_runtime(engine);
    if num_tools > 0 {
        let provider = Arc::new(build_catalog_provider(num_tools).expect("catalog provider"));
        runtime
            .register_provider(provider)
            .expect("register catalog provider");
    }
    runtime
}

fn bench_policy() -> ServerPolicy {
    ServerPolicy {
        allow_in_process_providers: true,
        allow_dev_none: true,
        default_sandbox_tier: Some(EnforcementTier::DevNone),
        default_workspace: Some(DefaultWorkspace::Empty),
        ..ServerPolicy::default()
    }
}

pub struct AxpServerHandle {
    pub client: Client,
    pub addr: Option<SocketAddr>,
    pub socket_path: Option<PathBuf>,
    _temp_dir: Option<TempDir>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl AxpServerHandle {
    pub async fn start_tcp(
        engine: SquareEngine,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::start_tcp_runtime(build_bench_runtime(engine)).await
    }

    pub async fn start_tcp_runtime(
        runtime: AxpRuntime,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let state = AppState::with_runtime(runtime).try_with_policy(bench_policy())?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (tx, rx) = oneshot::channel();

        let task = tokio::spawn(async move {
            let _ = serve_with_shutdown(listener, state, async move {
                let _ = rx.await;
            })
            .await;
        });

        let client = Client::new(format!("http://{addr}"))?;
        Ok(Self {
            client,
            addr: Some(addr),
            socket_path: None,
            _temp_dir: None,
            shutdown_tx: Some(tx),
            task: Some(task),
        })
    }

    #[cfg(unix)]
    pub async fn start_unix(
        engine: SquareEngine,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::start_unix_runtime(build_bench_runtime(engine)).await
    }

    #[cfg(unix)]
    pub async fn start_unix_runtime(
        runtime: AxpRuntime,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let state = AppState::with_runtime(runtime).try_with_policy(bench_policy())?;
        let temp_dir = TempDir::new()?;
        let socket_path = temp_dir.path().join("run").join("axp-bench.sock");
        let socket_path_srv = socket_path.clone();
        let (tx, rx) = oneshot::channel();

        let task = tokio::spawn(async move {
            let _ = serve_unix_with_shutdown(&socket_path_srv, state, async move {
                let _ = rx.await;
            })
            .await;
        });

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while !socket_path.exists() {
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "timed out waiting for unix socket {}",
                    socket_path.display()
                )
                .into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        let client = Client::new_unix(&socket_path)?;
        Ok(Self {
            client,
            addr: None,
            socket_path: Some(socket_path),
            _temp_dir: Some(temp_dir),
            shutdown_tx: Some(tx),
            task: Some(task),
        })
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

pub async fn open_bench_session_with_caps(
    client: &Client,
    caps: Vec<Capability>,
) -> Result<(SessionId, String), Box<dyn std::error::Error + Send + Sync>> {
    let resp = client
        .open_session(&SessionOpenRequest {
            capabilities: Some(caps),
            workspace: None,
            sandbox_tier: Some(EnforcementTier::DevNone),
            protocol_version: Some("0.2.0".to_string()),
            features: Vec::new(),
            required_guarantees: None,
            resources: Some(Vec::new()),
            profiles: None,
            required_profiles: None,
        })
        .await?;
    Ok((resp.session_id, resp.cap_token))
}

pub async fn open_bench_session(
    client: &Client,
) -> Result<(SessionId, String), Box<dyn std::error::Error + Send + Sync>> {
    open_bench_session_with_caps(client, vec![Capability(format!("tool:{CLICK_CAPABILITY}"))]).await
}

pub struct AxpReactiveSession {
    pub client: Client,
    pub session_id: SessionId,
    pub cap_token: String,
    pub subscription: Option<StateSubscription>,
    pub cur_target: Option<TargetView>,
}

impl AxpReactiveSession {
    pub async fn connect(
        client: Client,
        subscribe: bool,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::connect_with_caps(
            client,
            vec![Capability(format!("tool:{CLICK_CAPABILITY}"))],
            subscribe,
        )
        .await
    }

    pub async fn connect_with_caps(
        client: Client,
        caps: Vec<Capability>,
        subscribe: bool,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (session_id, cap_token) = open_bench_session_with_caps(&client, caps).await?;
        let (subscription, cur_target) = if subscribe {
            let sub = client
                .subscribe_state(&StateSubscribeRequest {
                    session_id: session_id.clone(),
                    cap_token: cap_token.clone(),
                    prefix: Some(TARGET_STATE_URI.to_string()),
                    from_seq: 0,
                })
                .await?;
            let read_resp = client
                .read_state(&StateReadRequest {
                    session_id: session_id.clone(),
                    cap_token: cap_token.clone(),
                    uri: TARGET_STATE_URI.to_string(),
                })
                .await?;
            let target: TargetView = serde_json::from_value(read_resp.value)?;
            (Some(sub), Some(target))
        } else {
            (None, None)
        };
        Ok(Self {
            client,
            session_id,
            cap_token,
            subscription,
            cur_target,
        })
    }

    pub async fn step_rpc(&mut self) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
        let read_resp = self
            .client
            .read_state(&StateReadRequest {
                session_id: self.session_id.clone(),
                cap_token: self.cap_token.clone(),
                uri: TARGET_STATE_URI.to_string(),
            })
            .await?;

        let target: TargetView = serde_json::from_value(read_resp.value)?;
        let job_resp = self
            .client
            .run_tool_sync(
                &self.session_id,
                &self.cap_token,
                CLICK_CAPABILITY,
                serde_json::json!({ "x": target.x, "y": target.y }),
                5000,
            )
            .await?;

        if !matches!(job_resp.status, Some(JobStatusProto::Exited { code: 0 })) {
            return Err(format!("job failed with status {:?}", job_resp.status).into());
        }
        let result = job_resp.result.ok_or("missing job result")?;
        let out: ClickOutput = serde_json::from_value(result)?;
        if !out.hit {
            return Err(format!("miss on seq {}", out.seq).into());
        }
        Ok(out.reaction_ns)
    }

    pub async fn step_sse(&mut self) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
        let target = match self.cur_target {
            Some(t) => t,
            None => {
                let read_resp = self
                    .client
                    .read_state(&StateReadRequest {
                        session_id: self.session_id.clone(),
                        cap_token: self.cap_token.clone(),
                        uri: TARGET_STATE_URI.to_string(),
                    })
                    .await?;
                serde_json::from_value(read_resp.value)?
            }
        };

        let job_resp = self
            .client
            .run_tool_sync(
                &self.session_id,
                &self.cap_token,
                CLICK_CAPABILITY,
                serde_json::json!({ "x": target.x, "y": target.y }),
                5000,
            )
            .await?;

        if !matches!(job_resp.status, Some(JobStatusProto::Exited { code: 0 })) {
            return Err(format!("job failed with status {:?}", job_resp.status).into());
        }
        let result = job_resp.result.ok_or("missing job result")?;
        let out: ClickOutput = serde_json::from_value(result)?;
        if !out.hit {
            return Err(format!("miss on seq {}", out.seq).into());
        }

        let sub = self
            .subscription
            .as_mut()
            .ok_or("step_sse requires subscribe=true")?;
        match sub.next_event().await? {
            Some(_) => {}
            None => return Err("SSE state subscription closed".into()),
        }

        self.cur_target = out.next;
        Ok(out.reaction_ns)
    }
}

pub async fn step_inproc(
    runtime: &AxpRuntime,
    session_id: &SessionId,
    cap_token: &str,
) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
    let state_resp = runtime.read_state(session_id, TARGET_STATE_URI)?;
    let target: TargetView = serde_json::from_value(state_resp.value)?;

    let job_resp = runtime
        .start_job_response(&JobStartRequest {
            session_id: session_id.clone(),
            cap_token: cap_token.to_string(),
            payload: JobPayload::Capability {
                name: CLICK_CAPABILITY.to_string(),
                params: serde_json::json!({ "x": target.x, "y": target.y }),
            },
            cwd: None,
            capabilities: Vec::new(),
            idempotency_key: None,
            dry_run: false,
            expected_revision: None,
            wait_ms: Some(5000),
        })
        .await?;

    if !matches!(job_resp.status, Some(JobStatusProto::Exited { code: 0 })) {
        return Err(format!("inproc job failed with status {:?}", job_resp.status).into());
    }
    let result = job_resp.result.ok_or("missing inproc job result")?;
    let out: ClickOutput = serde_json::from_value(result)?;
    if !out.hit {
        return Err(format!("inproc miss on seq {}", out.seq).into());
    }
    Ok(out.reaction_ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tcp_reactive_step_hits() {
        let engine = SquareEngine::new(42);
        let handle = AxpServerHandle::start_tcp(engine).await.unwrap();
        let mut session = AxpReactiveSession::connect(handle.client.clone(), false)
            .await
            .unwrap();
        let reaction_ns = session.step_rpc().await.unwrap();
        assert!(reaction_ns > 0);
        handle.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_reactive_step_hits() {
        let engine = SquareEngine::new(42);
        let handle = AxpServerHandle::start_unix(engine).await.unwrap();
        let mut session = AxpReactiveSession::connect(handle.client.clone(), false)
            .await
            .unwrap();
        let reaction_ns = session.step_rpc().await.unwrap();
        assert!(reaction_ns > 0);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn tcp_reactive_sse_step_hits() {
        let engine = SquareEngine::new(42);
        let handle = AxpServerHandle::start_tcp(engine).await.unwrap();
        let mut session = AxpReactiveSession::connect(handle.client.clone(), true)
            .await
            .unwrap();
        let reaction_ns = session.step_sse().await.unwrap();
        assert!(reaction_ns > 0);
        handle.shutdown().await;
    }
}
