use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axp_cu_core::{PixelFormat, RawFrame};
use axp_cu_reactive::{
    GridGrounder, Grounder, GroundingIntent, OnnxGrounder, OnnxGrounderConfig,
    OpenAiCompatGrounder, RemoteGrounderConfig,
};
use axp_proto::IndexRequest;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use axp_proto::Capability;

use crate::adapters::axp::{
    AxpReactiveSession, AxpServerHandle, CLICK_CAPABILITY, ClickOutput,
    build_bench_runtime_with_catalog,
};
use crate::adapters::mcp::{McpHttpClient, McpServerHandle};
use crate::engine::{ClickResult, GRID_SIZE, SquareEngine, Stats, TargetView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmMode {
    AxpAgent,
    McpAgent,
    VisualAgent,
    AxpCuLocalVisual,
    DualSpeed,
    All,
}

impl LlmMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AxpAgent => "axp-agent",
            Self::McpAgent => "mcp-agent",
            Self::VisualAgent => "visual-agent",
            Self::AxpCuLocalVisual => "axp-cu-local-visual",
            Self::DualSpeed => "dual-speed",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AxpAgent => "AXP Agent",
            Self::McpAgent => "MCP Agent",
            Self::VisualAgent => "Visual Computer Use",
            Self::AxpCuLocalVisual => "AXP-CU Local Visual",
            Self::DualSpeed => "Dual Speed",
            Self::All => "All",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub enum GrounderChoice {
    #[default]
    Grid,
    Remote(RemoteGrounderConfig),
    Onnx(OnnxGrounderConfig),
}

#[derive(Debug, Clone)]
pub struct LlmBenchConfig {
    pub mode: LlmMode,
    pub model: String,
    pub api_key_env: String,
    pub duration_secs: u64,
    pub warmup_hits: usize,
    pub catalog_tools: usize,
    pub seed: u64,
    pub no_thinking: bool,
    pub json: bool,
    pub trace_out: Option<PathBuf>,
    pub html_out: Option<PathBuf>,
    pub grounder: GrounderChoice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEvent {
    pub t_ms: f64,
    pub target_x: u8,
    pub target_y: u8,
    pub click_x: u8,
    pub click_y: u8,
    pub hit: bool,
    pub reaction_ms: f64,
    pub obs_ms: f64,
    pub llm_ms: f64,
    pub exec_ms: f64,
    pub tokens: u64,
    pub wire_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceTrack {
    pub mode: String,
    pub label: String,
    pub summary: LlmBenchReport,
    pub events: Vec<TraceEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchTrace {
    pub model: String,
    pub duration_secs: u64,
    pub catalog_tools: usize,
    pub tracks: Vec<TraceTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmBenchReport {
    pub mode: String,
    pub model: String,
    pub duration_secs: u64,
    pub hits: usize,
    pub misses: u64,
    pub accuracy_pct: f64,
    pub actions_per_60s: f64,
    pub stats: Stats,
    pub observe_mean_ms: f64,
    pub llm_mean_ms: f64,
    pub exec_mean_ms: f64,
    pub tokens_per_action: f64,
    pub bytes_per_action: f64,
    pub total_prompt_tokens: u64,
    pub total_output_tokens: u64,
    pub total_wire_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct LlmCallResult {
    pub x: u8,
    pub y: u8,
    pub llm_ns: u64,
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub req_bytes: u64,
    pub resp_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct StructuredGeminiResult {
    pub text: String,
    pub llm_ns: u64,
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub req_bytes: u64,
    pub resp_bytes: u64,
}

fn extract_non_thought_text(v: &Value) -> Option<&str> {
    let parts = v["candidates"][0]["content"]["parts"].as_array()?;
    parts
        .iter()
        .rev()
        .find(|p| !p["thought"].as_bool().unwrap_or(false) && p["text"].is_string())
        .and_then(|p| p["text"].as_str())
        .or_else(|| parts.first().and_then(|p| p["text"].as_str()))
}

#[derive(Debug, Deserialize)]
struct CoordResponse {
    x: u8,
    y: u8,
}

pub struct GeminiClient {
    http: reqwest::Client,
    api_key: String,
    model: String,
    use_thinking_budget_zero: bool,
}

impl GeminiClient {
    pub fn new(
        api_key: String,
        model: String,
        no_thinking: bool,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let http = reqwest::Client::builder()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(4)
            .build()?;
        Ok(Self {
            http,
            api_key,
            model,
            use_thinking_budget_zero: no_thinking,
        })
    }

    pub async fn predict_coord(
        &mut self,
        system_instruction: &str,
        parts: Vec<Value>,
    ) -> Result<LlmCallResult, Box<dyn std::error::Error + Send + Sync>> {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            self.model
        );

        let mut gen_cfg = json!({
            "temperature": 0.0,
            "maxOutputTokens": 512,
            "responseMimeType": "application/json",
            "responseSchema": {
                "type": "OBJECT",
                "properties": {
                    "x": { "type": "INTEGER" },
                    "y": { "type": "INTEGER" }
                },
                "required": ["x", "y"]
            }
        });
        if self.use_thinking_budget_zero {
            gen_cfg["thinkingConfig"] = json!({ "thinkingBudget": 0 });
        }

        let mut body = json!({
            "systemInstruction": {
                "parts": [{ "text": system_instruction }]
            },
            "contents": [{
                "role": "user",
                "parts": parts
            }],
            "generationConfig": gen_cfg
        });

        let mut body_bytes = serde_json::to_vec(&body)?;
        let req_bytes = body_bytes.len() as u64;

        let t0 = Instant::now();
        let mut resp = self
            .http
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .header("content-type", "application/json")
            .body(body_bytes.clone())
            .send()
            .await?;

        if resp.status() == StatusCode::BAD_REQUEST && self.use_thinking_budget_zero {
            self.use_thinking_budget_zero = false;
            if let Some(obj) = body["generationConfig"].as_object_mut() {
                obj.remove("thinkingConfig");
            }
            body_bytes = serde_json::to_vec(&body)?;
            resp = self
                .http
                .post(&url)
                .header("x-goog-api-key", &self.api_key)
                .header("content-type", "application/json")
                .body(body_bytes)
                .send()
                .await?;
        }

        let status = resp.status();
        let resp_bytes_vec = resp.bytes().await?;
        let llm_ns = t0.elapsed().as_nanos() as u64;
        let resp_bytes = resp_bytes_vec.len() as u64;

        if !status.is_success() {
            let err_text = String::from_utf8_lossy(&resp_bytes_vec);
            return Err(format!("Gemini API error ({status}): {err_text}").into());
        }

        let v: Value = serde_json::from_slice(&resp_bytes_vec)?;
        let text = extract_non_thought_text(&v)
            .ok_or_else(|| format!("missing non-thought text part in response: {v}"))?;
        let coord: CoordResponse = serde_json::from_str(text)
            .map_err(|e| format!("failed to parse coord JSON '{text}': {e}"))?;

        let prompt_tokens = v["usageMetadata"]["promptTokenCount"].as_u64().unwrap_or(0);
        let output_tokens = v["usageMetadata"]["candidatesTokenCount"]
            .as_u64()
            .unwrap_or(0);

        Ok(LlmCallResult {
            x: coord.x,
            y: coord.y,
            llm_ns,
            prompt_tokens,
            output_tokens,
            req_bytes,
            resp_bytes,
        })
    }

    pub async fn generate_structured(
        &mut self,
        system_instruction: &str,
        contents: Vec<Value>,
        response_schema: Value,
        max_output_tokens: u32,
    ) -> Result<StructuredGeminiResult, Box<dyn std::error::Error + Send + Sync>> {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            self.model
        );

        let mut gen_cfg = json!({
            "temperature": 0.0,
            "maxOutputTokens": max_output_tokens,
            "responseMimeType": "application/json",
            "responseSchema": response_schema,
        });
        if self.use_thinking_budget_zero {
            gen_cfg["thinkingConfig"] = json!({ "thinkingBudget": 0 });
        }

        let mut body = json!({
            "systemInstruction": {
                "parts": [{ "text": system_instruction }]
            },
            "contents": contents,
            "generationConfig": gen_cfg
        });

        let mut body_bytes = serde_json::to_vec(&body)?;
        let req_bytes = body_bytes.len() as u64;

        let t0 = Instant::now();
        let mut resp = self
            .http
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .header("content-type", "application/json")
            .body(body_bytes.clone())
            .send()
            .await?;

        if resp.status() == StatusCode::BAD_REQUEST && self.use_thinking_budget_zero {
            self.use_thinking_budget_zero = false;
            if let Some(obj) = body["generationConfig"].as_object_mut() {
                obj.remove("thinkingConfig");
            }
            body_bytes = serde_json::to_vec(&body)?;
            resp = self
                .http
                .post(&url)
                .header("x-goog-api-key", &self.api_key)
                .header("content-type", "application/json")
                .body(body_bytes)
                .send()
                .await?;
        }

        let status = resp.status();
        let resp_bytes_vec = resp.bytes().await?;
        let llm_ns = t0.elapsed().as_nanos() as u64;
        let resp_bytes = resp_bytes_vec.len() as u64;

        if !status.is_success() {
            let err_text = String::from_utf8_lossy(&resp_bytes_vec);
            return Err(format!("Gemini API error ({status}): {err_text}").into());
        }

        let v: Value = serde_json::from_slice(&resp_bytes_vec)?;
        let text = extract_non_thought_text(&v)
            .ok_or_else(|| format!("missing non-thought text part in response: {v}"))?
            .to_string();

        let prompt_tokens = v["usageMetadata"]["promptTokenCount"].as_u64().unwrap_or(0);
        let output_tokens = v["usageMetadata"]["candidatesTokenCount"]
            .as_u64()
            .unwrap_or(0);

        Ok(StructuredGeminiResult {
            text,
            llm_ns,
            prompt_tokens,
            output_tokens,
            req_bytes,
            resp_bytes,
        })
    }
}

fn render_grid_rgb(target_x: u8, target_y: u8) -> (Vec<u8>, u32, u32) {
    const IMG_SIZE: usize = 256;
    const CELL_PX: usize = 16;
    const BG: [u8; 3] = [18, 22, 28];
    const GRID: [u8; 3] = [55, 65, 80];
    const TARGET: [u8; 3] = [34, 197, 94];

    let mut rgb = vec![0u8; IMG_SIZE * IMG_SIZE * 3];
    let tx = usize::from(target_x.min(GRID_SIZE - 1));
    let ty = usize::from(target_y.min(GRID_SIZE - 1));

    for py in 0..IMG_SIZE {
        let cy = py / CELL_PX;
        let on_h_line = py % CELL_PX == 0;
        for px in 0..IMG_SIZE {
            let cx = px / CELL_PX;
            let on_v_line = px % CELL_PX == 0;
            let color = if on_h_line || on_v_line {
                GRID
            } else if cx == tx && cy == ty {
                TARGET
            } else {
                BG
            };
            let idx = (py * IMG_SIZE + px) * 3;
            rgb[idx..idx + 3].copy_from_slice(&color);
        }
    }

    (rgb, IMG_SIZE as u32, IMG_SIZE as u32)
}

pub fn render_grid_png(target_x: u8, target_y: u8) -> Vec<u8> {
    let (rgb, width, height) = render_grid_rgb(target_x, target_y);
    let mut out = Vec::new();
    {
        let mut cursor = Cursor::new(&mut out);
        let mut encoder = png::Encoder::new(&mut cursor, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&rgb).expect("png data");
    }
    out
}

pub async fn run_llm_bench(
    cfg: &LlmBenchConfig,
) -> Result<Vec<LlmBenchReport>, Box<dyn std::error::Error + Send + Sync>> {
    let modes = match cfg.mode {
        LlmMode::All => vec![LlmMode::AxpAgent, LlmMode::McpAgent, LlmMode::VisualAgent],
        LlmMode::DualSpeed => vec![
            LlmMode::VisualAgent,
            LlmMode::AxpAgent,
            LlmMode::AxpCuLocalVisual,
        ],
        other => vec![other],
    };

    let needs_llm = modes.iter().any(|m| {
        matches!(
            m,
            LlmMode::AxpAgent | LlmMode::McpAgent | LlmMode::VisualAgent
        )
    });
    let mut client = if needs_llm {
        let api_key = std::env::var(&cfg.api_key_env).map_err(|_| {
            format!(
                "missing API key env var '{}' (set it before running `axp-bench llm`)",
                cfg.api_key_env
            )
        })?;
        if api_key.trim().is_empty() {
            return Err(format!("API key env var '{}' is empty", cfg.api_key_env).into());
        }
        Some(GeminiClient::new(
            api_key,
            cfg.model.clone(),
            cfg.no_thinking,
        )?)
    } else {
        None
    };

    let mut reports = Vec::with_capacity(modes.len());
    let mut tracks = Vec::with_capacity(modes.len());

    for mode in modes {
        eprintln!(
            "[axp-bench] running {} (model={}, duration={}s, catalog_tools={})...",
            mode.as_str(),
            cfg.model,
            cfg.duration_secs,
            cfg.catalog_tools
        );
        let track = match mode {
            LlmMode::AxpAgent => {
                let c = client.as_mut().ok_or("missing Gemini client")?;
                run_axp_agent(cfg, c).await?
            }
            LlmMode::McpAgent => {
                let c = client.as_mut().ok_or("missing Gemini client")?;
                run_mcp_agent(cfg, c).await?
            }
            LlmMode::VisualAgent => {
                let c = client.as_mut().ok_or("missing Gemini client")?;
                run_visual_agent(cfg, c).await?
            }
            LlmMode::AxpCuLocalVisual => run_axp_cu_local_visual(cfg).await?,
            LlmMode::DualSpeed | LlmMode::All => unreachable!(),
        };
        reports.push(track.summary.clone());
        tracks.push(track);
    }

    if cfg.trace_out.is_some() || cfg.html_out.is_some() {
        let trace = BenchTrace {
            model: cfg.model.clone(),
            duration_secs: cfg.duration_secs,
            catalog_tools: cfg.catalog_tools,
            tracks,
        };
        if let Some(path) = &cfg.trace_out {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, serde_json::to_string_pretty(&trace)?)?;
        }
        if let Some(path) = &cfg.html_out {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            let template = include_str!("../visualizer/replay.html");
            let json = serde_json::to_string(&trace)?;
            let html = template.replacen(
                "window.__AXP_TRACE__ = null;",
                &format!("window.__AXP_TRACE__ = {json};"),
                1,
            );
            std::fs::write(path, html)?;
        }
    }

    Ok(reports)
}

#[derive(Default)]
struct ActionAccum {
    hits: usize,
    misses: u64,
    total_ns: Vec<u64>,
    obs_ns_sum: u128,
    llm_ns_sum: u128,
    exec_ns_sum: u128,
    prompt_tokens: u64,
    output_tokens: u64,
    wire_bytes: u64,
    events: Vec<TraceEvent>,
}

impl ActionAccum {
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        is_warmup: bool,
        t_ms: f64,
        target_x: u8,
        target_y: u8,
        hit: bool,
        obs_ns: u64,
        llm: &LlmCallResult,
        exec_ns: u64,
        extra_wire_bytes: u64,
    ) {
        if is_warmup {
            return;
        }
        if hit {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        let total = obs_ns + llm.llm_ns + exec_ns;
        let wire = llm.req_bytes + llm.resp_bytes + extra_wire_bytes;
        self.total_ns.push(total);
        self.obs_ns_sum += u128::from(obs_ns);
        self.llm_ns_sum += u128::from(llm.llm_ns);
        self.exec_ns_sum += u128::from(exec_ns);
        self.prompt_tokens += llm.prompt_tokens;
        self.output_tokens += llm.output_tokens;
        self.wire_bytes += wire;
        if self.events.len() < 5_000 {
            self.events.push(TraceEvent {
                t_ms,
                target_x,
                target_y,
                click_x: llm.x,
                click_y: llm.y,
                hit,
                reaction_ms: total as f64 / 1_000_000.0,
                obs_ms: obs_ns as f64 / 1_000_000.0,
                llm_ms: llm.llm_ns as f64 / 1_000_000.0,
                exec_ms: exec_ns as f64 / 1_000_000.0,
                tokens: llm.prompt_tokens + llm.output_tokens,
                wire_bytes: wire,
            });
        }
    }

    fn into_track(self, mode: LlmMode, cfg: &LlmBenchConfig) -> TraceTrack {
        let actions = self.hits as u64 + self.misses;
        let accuracy_pct = if actions == 0 {
            0.0
        } else {
            (self.hits as f64 / actions as f64) * 100.0
        };
        let actions_per_60s = if cfg.duration_secs == 0 {
            0.0
        } else {
            (self.hits as f64 / cfg.duration_secs as f64) * 60.0
        };
        let stats = Stats::from_nanos(self.total_ns);
        let denom = actions.max(1) as f64;
        let summary = LlmBenchReport {
            mode: mode.as_str().to_string(),
            model: cfg.model.clone(),
            duration_secs: cfg.duration_secs,
            hits: self.hits,
            misses: self.misses,
            accuracy_pct,
            actions_per_60s,
            stats,
            observe_mean_ms: (self.obs_ns_sum as f64 / denom) / 1_000_000.0,
            llm_mean_ms: (self.llm_ns_sum as f64 / denom) / 1_000_000.0,
            exec_mean_ms: (self.exec_ns_sum as f64 / denom) / 1_000_000.0,
            tokens_per_action: (self.prompt_tokens + self.output_tokens) as f64 / denom,
            bytes_per_action: self.wire_bytes as f64 / denom,
            total_prompt_tokens: self.prompt_tokens,
            total_output_tokens: self.output_tokens,
            total_wire_bytes: self.wire_bytes,
        };
        TraceTrack {
            mode: mode.as_str().to_string(),
            label: mode.label().to_string(),
            summary,
            events: self.events,
        }
    }
}

async fn run_axp_agent(
    cfg: &LlmBenchConfig,
    llm: &mut GeminiClient,
) -> Result<TraceTrack, Box<dyn std::error::Error + Send + Sync>> {
    let engine = SquareEngine::new(cfg.seed);
    let runtime = build_bench_runtime_with_catalog(engine.clone(), cfg.catalog_tools);

    #[cfg(unix)]
    let server = AxpServerHandle::start_unix_runtime(runtime).await?;
    #[cfg(not(unix))]
    let server = AxpServerHandle::start_tcp_runtime(runtime).await?;

    let mut caps = Vec::with_capacity(cfg.catalog_tools + 1);
    caps.push(Capability(format!("tool:{CLICK_CAPABILITY}")));
    for i in 0..cfg.catalog_tools {
        caps.push(Capability(format!("tool:tool_{i:03}")));
    }

    let client = server.client.clone();
    let mut session = AxpReactiveSession::connect_with_caps(client, caps, true).await?;

    let index_resp = session
        .client
        .index(&IndexRequest {
            session_id: session.session_id.clone(),
            cap_token: session.cap_token.clone(),
            namespace: None,
            query: None,
            limit: Some(cfg.catalog_tools + 16),
            cursor: None,
        })
        .await?;
    let index_json = serde_json::to_string(&index_resp)?;
    let system_instruction = format!(
        "You are an AXP agent controlling a 16x16 grid. \
         Read the target state JSON {{\"seq\":N,\"x\":X,\"y\":Y}} and return JSON {{\"x\": X, \"y\": Y}} to click it via `{CLICK_CAPABILITY}`.\n\
         Compact AXP index:\n{index_json}"
    );

    let mut acc = ActionAccum::default();
    let mut warmup_left = cfg.warmup_hits;
    let mut deadline = if warmup_left == 0 {
        Some(Instant::now() + Duration::from_secs(cfg.duration_secs))
    } else {
        None
    };

    loop {
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            break;
        }

        let t_obs0 = Instant::now();
        let target = session
            .cur_target
            .unwrap_or_else(|| TargetView::from(engine.current_target()));
        let obs_ns = t_obs0.elapsed().as_nanos() as u64;

        let state_text = serde_json::to_string(&target)?;
        let llm_res = llm
            .predict_coord(&system_instruction, vec![json!({ "text": state_text })])
            .await?;

        let t_exec0 = Instant::now();
        let job_resp = session
            .client
            .run_tool_sync(
                &session.session_id,
                &session.cap_token,
                CLICK_CAPABILITY,
                json!({ "x": llm_res.x, "y": llm_res.y }),
                5000,
            )
            .await?;
        let result = job_resp.result.ok_or("missing job result")?;
        let out: ClickOutput = serde_json::from_value(result)?;

        if out.hit {
            if let Some(sub) = session.subscription.as_mut()
                && sub.next_event().await?.is_none()
            {
                return Err("SSE state subscription closed".into());
            }
            session.cur_target = out.next;
        }
        let exec_ns = t_exec0.elapsed().as_nanos() as u64;

        if warmup_left > 0 {
            warmup_left -= 1;
            if warmup_left == 0 {
                deadline = Some(Instant::now() + Duration::from_secs(cfg.duration_secs));
            }
        } else {
            let t_ms = deadline
                .map(|dl| {
                    let total = Duration::from_secs(cfg.duration_secs);
                    let rem = dl.saturating_duration_since(Instant::now());
                    total.saturating_sub(rem).as_secs_f64() * 1000.0
                })
                .unwrap_or(0.0);
            acc.record(
                false, t_ms, target.x, target.y, out.hit, obs_ns, &llm_res, exec_ns, 0,
            );
        }
    }

    drop(session);
    server.shutdown().await;
    Ok(acc.into_track(LlmMode::AxpAgent, cfg))
}

async fn run_axp_cu_local_visual(
    cfg: &LlmBenchConfig,
) -> Result<TraceTrack, Box<dyn std::error::Error + Send + Sync>> {
    let engine = SquareEngine::new(cfg.seed);
    let runtime = build_bench_runtime_with_catalog(engine.clone(), cfg.catalog_tools);

    #[cfg(unix)]
    let server = AxpServerHandle::start_unix_runtime(runtime).await?;
    #[cfg(not(unix))]
    let server = AxpServerHandle::start_tcp_runtime(runtime).await?;

    let mut caps = Vec::with_capacity(cfg.catalog_tools + 1);
    caps.push(Capability(format!("tool:{CLICK_CAPABILITY}")));
    for i in 0..cfg.catalog_tools {
        caps.push(Capability(format!("tool:tool_{i:03}")));
    }

    let grounder: Arc<dyn Grounder> = match &cfg.grounder {
        GrounderChoice::Grid => Arc::new(GridGrounder::default()),
        GrounderChoice::Remote(rc) => Arc::new(OpenAiCompatGrounder::new(rc.clone())?),
        GrounderChoice::Onnx(oc) => Arc::new(OnnxGrounder::new(oc.clone())?),
    };

    let client = server.client.clone();
    let mut session = AxpReactiveSession::connect_with_caps(client, caps, true).await?;

    let mut acc = ActionAccum::default();
    let warmup_limit = Instant::now() + Duration::from_secs(cfg.duration_secs.max(30));
    let mut warmup_left = cfg.warmup_hits;
    let mut deadline = if warmup_left == 0 {
        Some(Instant::now() + Duration::from_secs(cfg.duration_secs))
    } else {
        None
    };

    loop {
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            break;
        }

        let t_obs0 = Instant::now();
        let target = session
            .cur_target
            .unwrap_or_else(|| TargetView::from(engine.current_target()));
        let (rgb, width, height) = render_grid_rgb(target.x, target.y);
        let frame_bytes_len = rgb.len() as u64;
        let frame = RawFrame {
            width,
            height,
            format: PixelFormat::Rgb8,
            bytes: rgb,
            display: None,
        };
        let obs_ns = t_obs0.elapsed().as_nanos() as u64;

        let t_det0 = Instant::now();
        let intent = GroundingIntent::new("green target square");
        let Some(detected) = grounder.ground(&frame, &intent).await? else {
            acc.misses += 1;
            // Nothing was found before the measured time began, so it may never begin.
            if deadline.is_none() && Instant::now() >= warmup_limit {
                return Err("the grounding model found no target during the warm-up".into());
            }
            continue;
        };
        let cell_w = f64::from(width) / f64::from(GRID_SIZE);
        let cell_h = f64::from(height) / f64::from(GRID_SIZE);
        let col = (f64::from(detected.x) / cell_w)
            .floor()
            .clamp(0.0, f64::from(GRID_SIZE - 1)) as u8;
        let row = (f64::from(detected.y) / cell_h)
            .floor()
            .clamp(0.0, f64::from(GRID_SIZE - 1)) as u8;
        let detect_ns = t_det0.elapsed().as_nanos() as u64;

        let t_exec0 = Instant::now();
        let req_args = json!({ "x": col, "y": row });
        let rpc_req_bytes = serde_json::to_vec(&req_args)?.len() as u64;
        let job_resp = session
            .client
            .run_tool_sync(
                &session.session_id,
                &session.cap_token,
                CLICK_CAPABILITY,
                req_args,
                5000,
            )
            .await?;
        let result = job_resp.result.ok_or("missing job result")?;
        let rpc_resp_bytes = serde_json::to_vec(&result)?.len() as u64;
        let out: ClickOutput = serde_json::from_value(result)?;

        if out.hit {
            if let Some(sub) = session.subscription.as_mut()
                && sub.next_event().await?.is_none()
            {
                return Err("SSE state subscription closed".into());
            }
            session.cur_target = out.next;
        }
        let exec_ns = t_exec0.elapsed().as_nanos() as u64;

        if warmup_left > 0 {
            warmup_left -= 1;
            if warmup_left == 0 {
                deadline = Some(Instant::now() + Duration::from_secs(cfg.duration_secs));
            }
        } else {
            let t_ms = deadline
                .map(|dl| {
                    let total = Duration::from_secs(cfg.duration_secs);
                    let rem = dl.saturating_duration_since(Instant::now());
                    total.saturating_sub(rem).as_secs_f64() * 1000.0
                })
                .unwrap_or(0.0);
            let llm_res = LlmCallResult {
                x: col,
                y: row,
                llm_ns: detect_ns,
                prompt_tokens: 0,
                output_tokens: 0,
                req_bytes: frame_bytes_len,
                resp_bytes: 0,
            };
            acc.record(
                false,
                t_ms,
                target.x,
                target.y,
                out.hit,
                obs_ns,
                &llm_res,
                exec_ns,
                rpc_req_bytes + rpc_resp_bytes,
            );
        }
    }

    drop(session);
    server.shutdown().await;
    Ok(acc.into_track(LlmMode::AxpCuLocalVisual, cfg))
}

async fn run_mcp_agent(
    cfg: &LlmBenchConfig,
    llm: &mut GeminiClient,
) -> Result<TraceTrack, Box<dyn std::error::Error + Send + Sync>> {
    let engine = SquareEngine::new(cfg.seed);
    let server = McpServerHandle::start_with_tools(engine, cfg.catalog_tools).await?;
    let mut mcp = McpHttpClient::connect(server.addr).await?;

    let tools_list = mcp.rpc("tools/list", json!({})).await?;
    let tools_json = serde_json::to_string(&tools_list)?;
    let system_instruction = format!(
        "You are an MCP agent controlling a 16x16 grid. \
         Read the `get_target` tool result JSON and return JSON {{\"x\": X, \"y\": Y}} to call `click_target`.\n\
         MCP tools/list:\n{tools_json}"
    );

    let mut acc = ActionAccum::default();
    let mut warmup_left = cfg.warmup_hits;
    let mut deadline = if warmup_left == 0 {
        Some(Instant::now() + Duration::from_secs(cfg.duration_secs))
    } else {
        None
    };

    loop {
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            break;
        }

        let bytes_before =
            mcp.bytes_sent.load(Ordering::Relaxed) + mcp.bytes_recv.load(Ordering::Relaxed);

        let t_obs0 = Instant::now();
        let target_val = mcp
            .rpc(
                "tools/call",
                json!({ "name": "get_target", "arguments": {} }),
            )
            .await?;
        let obs_ns = t_obs0.elapsed().as_nanos() as u64;

        let llm_res = llm
            .predict_coord(
                &system_instruction,
                vec![json!({ "text": serde_json::to_string(&target_val)? })],
            )
            .await?;

        let t_exec0 = Instant::now();
        let click_val = mcp
            .rpc(
                "tools/call",
                json!({
                    "name": "click_target",
                    "arguments": { "x": llm_res.x, "y": llm_res.y }
                }),
            )
            .await?;
        let exec_ns = t_exec0.elapsed().as_nanos() as u64;

        let bytes_after =
            mcp.bytes_sent.load(Ordering::Relaxed) + mcp.bytes_recv.load(Ordering::Relaxed);
        let extra_wire = bytes_after.saturating_sub(bytes_before);

        let hit = click_val
            .get("content")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("text"))
            .and_then(|t| t.as_str())
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.get("hit").and_then(|b| b.as_bool()))
            .or_else(|| click_val.get("hit").and_then(|b| b.as_bool()))
            .unwrap_or(false);
        if warmup_left > 0 {
            warmup_left -= 1;
            if warmup_left == 0 {
                deadline = Some(Instant::now() + Duration::from_secs(cfg.duration_secs));
            }
        } else {
            let t_ms = deadline
                .map(|dl| {
                    let total = Duration::from_secs(cfg.duration_secs);
                    let rem = dl.saturating_duration_since(Instant::now());
                    total.saturating_sub(rem).as_secs_f64() * 1000.0
                })
                .unwrap_or(0.0);
            let target_x = target_val.get("x").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            let target_y = target_val.get("y").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            acc.record(
                false, t_ms, target_x, target_y, hit, obs_ns, &llm_res, exec_ns, extra_wire,
            );
        }
    }

    drop(mcp);
    server.shutdown().await;
    Ok(acc.into_track(LlmMode::McpAgent, cfg))
}

async fn run_visual_agent(
    cfg: &LlmBenchConfig,
    llm: &mut GeminiClient,
) -> Result<TraceTrack, Box<dyn std::error::Error + Send + Sync>> {
    let engine = SquareEngine::new(cfg.seed);
    let system_instruction = "You are a visual computer-use agent looking at a 256x256 PNG image of a 16x16 grid \
         (columns x=0..15 left-to-right, rows y=0..15 top-to-bottom). \
         Find the single bright green cell and return JSON {\"x\": col, \"y\": row}.";

    let mut acc = ActionAccum::default();
    let mut warmup_left = cfg.warmup_hits;
    let mut deadline = if warmup_left == 0 {
        Some(Instant::now() + Duration::from_secs(cfg.duration_secs))
    } else {
        None
    };

    loop {
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            break;
        }

        let t_obs0 = Instant::now();
        let target = engine.current_target();
        let png_bytes = render_grid_png(target.x, target.y);
        let b64 = BASE64.encode(&png_bytes);
        let obs_ns = t_obs0.elapsed().as_nanos() as u64;

        let llm_res = llm
            .predict_coord(
                system_instruction,
                vec![json!({
                    "inlineData": {
                        "mimeType": "image/png",
                        "data": b64
                    }
                })],
            )
            .await?;

        let t_exec0 = Instant::now();
        let hit = matches!(engine.click(llm_res.x, llm_res.y), ClickResult::Hit { .. });
        let exec_ns = t_exec0.elapsed().as_nanos() as u64;

        if warmup_left > 0 {
            warmup_left -= 1;
            if warmup_left == 0 {
                deadline = Some(Instant::now() + Duration::from_secs(cfg.duration_secs));
            }
        } else {
            let t_ms = deadline
                .map(|dl| {
                    let total = Duration::from_secs(cfg.duration_secs);
                    let rem = dl.saturating_duration_since(Instant::now());
                    total.saturating_sub(rem).as_secs_f64() * 1000.0
                })
                .unwrap_or(0.0);
            acc.record(
                false, t_ms, target.x, target.y, hit, obs_ns, &llm_res, exec_ns, 0,
            );
        }
    }

    Ok(acc.into_track(LlmMode::VisualAgent, cfg))
}

pub fn print_llm_table(reports: &[LlmBenchReport]) {
    println!(
        "{:<13} {:>5} {:>6} {:>6} {:>11} {:>8} {:>8} {:>8} {:>7} {:>8} {:>8} {:>8} {:>9}",
        "Mode",
        "Hits",
        "Misses",
        "Acc%",
        "Actions/60s",
        "Mean(ms)",
        "p50(ms)",
        "p95(ms)",
        "Obs(ms)",
        "LLM(ms)",
        "Exec(ms)",
        "Tok/act",
        "Bytes/act"
    );
    for r in reports {
        println!(
            "{:<13} {:>5} {:>6} {:>5.1}% {:>11.1} {:>8.2} {:>8.2} {:>8.2} {:>7.2} {:>8.2} {:>8.2} {:>8.1} {:>9.0}",
            r.mode,
            r.hits,
            r.misses,
            r.accuracy_pct,
            r.actions_per_60s,
            r.stats.mean_us / 1_000.0,
            r.stats.p50_us / 1_000.0,
            r.stats.p95_us / 1_000.0,
            r.observe_mean_ms,
            r.llm_mean_ms,
            r.exec_mean_ms,
            r.tokens_per_action,
            r.bytes_per_action,
        );
    }
    println!("\nSkydive Reference Ratios:");
    for r in reports {
        println!(
            "  {:<13} vs Old CU (12/60s): {:>6.2}x | vs Skydive Default (210/60s): {:>5.2}x | vs Skydive Fastest (322/60s): {:>5.2}x",
            r.mode,
            r.actions_per_60s / 12.0,
            r.actions_per_60s / 210.0,
            r.actions_per_60s / 322.0,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_grid_png_valid_and_deterministic() {
        let a = render_grid_png(3, 11);
        let b = render_grid_png(3, 11);
        assert!(!a.is_empty());
        assert_eq!(&a[..4], b"\x89PNG");
        assert_eq!(a, b);
    }
}
