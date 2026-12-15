use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

use crate::engine::{ClickResult, SquareEngine, TargetView};

#[derive(Debug, Deserialize)]
struct RpcRequest {
    #[allow(dead_code)]
    jsonrpc: String,
    id: Value,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

#[derive(Clone)]
struct McpState {
    engine: SquareEngine,
    tools_list_result: Value,
}

fn build_catalog_tools(num_tools: usize) -> Value {
    let tools: Vec<Value> = (0..num_tools)
        .map(|i| {
            json!({
                "name": format!("tool_{i:03}"),
                "description": format!("Execute catalog operation {i} with validated parameters"),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "description": "Target resource identifier" },
                        "count": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Number of items to process" },
                        "dry_run": { "type": "boolean", "description": "Validate without mutating state" },
                        "mode": { "type": "string", "enum": ["fast", "safe", "strict"], "description": "Execution mode" }
                    },
                    "required": ["target", "count"]
                }
            })
        })
        .collect();
    json!({ "tools": tools })
}

async fn handle_mcp(
    State(state): State<McpState>,
    Json(req): Json<RpcRequest>,
) -> Json<RpcResponse> {
    let engine = &state.engine;
    let result = match req.method.as_str() {
        "tools/list" => Ok(state.tools_list_result.clone()),
        "tools/call" => {
            let name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match name {
                "get_target" => {
                    let target = TargetView::from(engine.current_target());
                    let text = serde_json::to_string(&target).unwrap_or_default();
                    Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }))
                }
                "click_target" => {
                    let x = args
                        .get("x")
                        .and_then(|v| v.as_u64())
                        .and_then(|v| u8::try_from(v).ok())
                        .unwrap_or(u8::MAX);
                    let y = args
                        .get("y")
                        .and_then(|v| v.as_u64())
                        .and_then(|v| u8::try_from(v).ok())
                        .unwrap_or(u8::MAX);
                    let payload = match engine.click(x, y) {
                        ClickResult::Hit {
                            seq,
                            reaction_ns,
                            next,
                        } => json!({
                            "hit": true,
                            "seq": seq,
                            "reaction_ns": reaction_ns,
                            "next": TargetView::from(next),
                        }),
                        ClickResult::Miss { expected_seq, .. } => json!({
                            "hit": false,
                            "seq": expected_seq,
                            "reaction_ns": 0,
                        }),
                    };
                    let text = serde_json::to_string(&payload).unwrap_or_default();
                    Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }))
                }
                other => Err(json!({
                    "code": -32601,
                    "message": format!("unknown tool: {other}")
                })),
            }
        }
        other => Err(json!({
            "code": -32601,
            "message": format!("method not found: {other}")
        })),
    };

    match result {
        Ok(val) => Json(RpcResponse {
            jsonrpc: "2.0",
            id: req.id,
            result: Some(val),
            error: None,
        }),
        Err(err) => Json(RpcResponse {
            jsonrpc: "2.0",
            id: req.id,
            result: None,
            error: Some(err),
        }),
    }
}

pub struct McpServerHandle {
    pub addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl McpServerHandle {
    pub async fn start(
        engine: SquareEngine,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let tools_list_result = json!({
            "tools": [
                {
                    "name": "get_target",
                    "description": "Get the current 16x16 target square",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "additionalProperties": false
                    }
                },
                {
                    "name": "click_target",
                    "description": "Click a square on the 16x16 grid",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "integer", "minimum": 0, "maximum": 15 },
                            "y": { "type": "integer", "minimum": 0, "maximum": 15 }
                        },
                        "required": ["x", "y"]
                    }
                }
            ]
        });
        Self::start_with_state(McpState {
            engine,
            tools_list_result,
        })
        .await
    }

    pub async fn start_with_tools(
        engine: SquareEngine,
        num_tools: usize,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::start_with_state(McpState {
            engine,
            tools_list_result: build_catalog_tools(num_tools),
        })
        .await
    }

    async fn start_with_state(
        state: McpState,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let app = Router::new()
            .route("/mcp", post(handle_mcp))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (tx, rx) = oneshot::channel();

        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(Self {
            addr,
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

pub struct McpHttpClient {
    addr: SocketAddr,
    stream: BufReader<TcpStream>,
    next_id: u64,
    pub bytes_sent: AtomicU64,
    pub bytes_recv: AtomicU64,
}

impl McpHttpClient {
    pub async fn connect(
        addr: SocketAddr,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        Ok(Self {
            addr,
            stream: BufReader::new(stream),
            next_id: 1,
            bytes_sent: AtomicU64::new(0),
            bytes_recv: AtomicU64::new(0),
        })
    }

    pub async fn rpc(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let id = self.next_id;
        self.next_id += 1;

        let body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;

        let header = format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            self.addr,
            body.len()
        );

        let total_sent = header.len() + body.len();
        self.stream.get_mut().write_all(header.as_bytes()).await?;
        self.stream.get_mut().write_all(&body).await?;
        self.stream.get_mut().flush().await?;
        self.bytes_sent
            .fetch_add(total_sent as u64, Ordering::Relaxed);

        let mut content_length: usize = 0;
        let mut header_bytes: usize = 0;
        loop {
            let mut line = String::new();
            let n = self.stream.read_line(&mut line).await?;
            if n == 0 {
                return Err("unexpected EOF reading MCP HTTP response".into());
            }
            header_bytes += n;
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse::<usize>()?;
                }
            }
        }

        let mut resp_body = vec![0u8; content_length];
        self.stream.read_exact(&mut resp_body).await?;
        self.bytes_recv
            .fetch_add((header_bytes + content_length) as u64, Ordering::Relaxed);

        let val: Value = serde_json::from_slice(&resp_body)?;
        if let Some(err) = val.get("error") {
            return Err(format!("MCP RPC error: {err}").into());
        }
        Ok(val.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn tools_list(&mut self) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        self.rpc("tools/list", json!({})).await
    }

    pub async fn step_reactive(&mut self) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
        let target_res = self
            .rpc(
                "tools/call",
                json!({ "name": "get_target", "arguments": {} }),
            )
            .await?;
        let text = target_res
            .pointer("/content/0/text")
            .and_then(|v| v.as_str())
            .ok_or("missing get_target text")?;
        let target: TargetView = serde_json::from_str(text)?;

        let click_res = self
            .rpc(
                "tools/call",
                json!({
                    "name": "click_target",
                    "arguments": { "x": target.x, "y": target.y }
                }),
            )
            .await?;
        let click_text = click_res
            .pointer("/content/0/text")
            .and_then(|v| v.as_str())
            .ok_or("missing click_target text")?;
        let click_val: Value = serde_json::from_str(click_text)?;
        let hit = click_val
            .get("hit")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !hit {
            return Err("MCP click_target missed".into());
        }
        Ok(click_val
            .get("reaction_ns")
            .and_then(|v| v.as_u64())
            .unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_reactive_step_hits() {
        let engine = SquareEngine::new(42);
        let server = McpServerHandle::start(engine).await.unwrap();
        let mut client = McpHttpClient::connect(server.addr).await.unwrap();
        let list = client.tools_list().await.unwrap();
        assert!(list.get("tools").is_some());
        let reaction_ns = client.step_reactive().await.unwrap();
        assert!(reaction_ns > 0);
        assert!(client.bytes_sent.load(Ordering::Relaxed) > 0);
        assert!(client.bytes_recv.load(Ordering::Relaxed) > 0);
        server.shutdown().await;
    }
}
