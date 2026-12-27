use std::fs;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axp_client::Client;
use axp_core::{AxpRuntime, InProcessOutput, InProcessProvider};
use axp_proto::IndexRequest;
use axum::Json;
use axum::extract::State;
use axum::routing::post;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::adapters::axp::{AxpServerHandle, open_bench_session_with_caps};
use crate::llm::GeminiClient;
use axp_proto::Capability;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsworldMode {
    AxpAgent,
    McpAgent,
    All,
}

impl OsworldMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AxpAgent => "axp-agent",
            Self::McpAgent => "mcp-agent",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OsworldBenchConfig {
    pub mode: OsworldMode,
    pub model: String,
    pub api_key_env: String,
    pub catalog_tools: usize,
    pub max_turns: usize,
    pub tasks: usize,
    pub no_thinking: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsworldTaskResult {
    pub id: String,
    pub osworld_ref: String,
    pub passed: bool,
    pub wall_ms: f64,
    pub turns: usize,
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub wire_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsworldModeReport {
    pub mode: String,
    pub model: String,
    pub tasks_total: usize,
    pub tasks_passed: usize,
    pub mean_s: f64,
    pub p50_s: f64,
    pub turns_per_task: f64,
    pub tokens_per_task: f64,
    pub bytes_per_task: f64,
    pub results: Vec<OsworldTaskResult>,
}

pub struct OsworldTask {
    pub id: &'static str,
    pub osworld_ref: &'static str,
    pub instruction: &'static str,
    pub setup: fn(&Path),
    pub evaluate: fn(&Path) -> bool,
}

pub fn all_tasks() -> Vec<OsworldTask> {
    vec![
        OsworldTask {
            id: "T01_copy_jpgs",
            osworld_ref: "23393935",
            instruction: "Recursively find all .jpg files inside 'photos/' and copy them into 'cpjpg/' (flat or preserving names, only .jpg files, no .png or .txt).",
            setup: setup_t01,
            evaluate: eval_t01,
        },
        OsworldTask {
            id: "T02_copy_failed_ipynb",
            osworld_ref: "5c1075ca",
            instruction: "Recursively find all '*failed.ipynb' files inside 'notebooks/' and copy them into 'fails/' preserving their relative directory hierarchy under 'notebooks/'.",
            setup: setup_t02,
            evaluate: eval_t02,
        },
        OsworldTask {
            id: "T03_count_php_lines",
            osworld_ref: "4127319a",
            instruction: "Count the total number of lines across all .php files recursively inside 'src/' (ignore .js files) and write the exact integer to 'php_lines.txt'.",
            setup: setup_t03,
            evaluate: eval_t03,
        },
        OsworldTask {
            id: "T04_csv_aggregate",
            osworld_ref: "osworld-csv-agg",
            instruction: "Read 'sales.csv' (columns: region,amount), sum the integer amount per region, and write a JSON object {\"east\": ..., \"west\": ..., \"north\": ...} to 'summary.json'.",
            setup: setup_t04,
            evaluate: eval_t04,
        },
        OsworldTask {
            id: "T05_log_triage",
            osworld_ref: "osworld-log-triage",
            instruction: "Read 'app.log', count occurrences of each unique ERR_* code (e.g. ERR_TIMEOUT, ERR_AUTH, ERR_DISK), and write the JSON object of counts to 'errors.json'.",
            setup: setup_t05,
            evaluate: eval_t05,
        },
        OsworldTask {
            id: "T06_config_migrate",
            osworld_ref: "osworld-cfg-migrate",
            instruction: "For every 'services/*/config.json' file, set \"tls\": true and increment \"port\" by 1000 while preserving all other keys.",
            setup: setup_t06,
            evaluate: eval_t06,
        },
        OsworldTask {
            id: "T07_fix_python_bug",
            osworld_ref: "osworld-py-fix",
            instruction: "Fix the off-by-one bug in 'calc.py' so that running 'python3 test_calc.py' exits with code 0.",
            setup: setup_t07,
            evaluate: eval_t07,
        },
        OsworldTask {
            id: "T08_normalize_filenames",
            osworld_ref: "osworld-norm-names",
            instruction: "Rename all files in 'uploads/' to lowercase with spaces replaced by underscores ('_').",
            setup: setup_t08,
            evaluate: eval_t08,
        },
        OsworldTask {
            id: "T09_json_filter_sort",
            osworld_ref: "osworld-json-sort",
            instruction: "Read 'users.json', filter to only users where active == true, sort descending by score, and write the resulting JSON array to 'top_active.json'.",
            setup: setup_t09,
            evaluate: eval_t09,
        },
        OsworldTask {
            id: "T10_multi_file_report",
            osworld_ref: "osworld-multi-report",
            instruction: "Using 'orders.jsonl' and 'prices.json', compute total revenue per customer and write 'top_customer.json' with {\"customer\": \"<name>\", \"revenue\": <int>} for the highest-revenue customer.",
            setup: setup_t10,
            evaluate: eval_t10,
        },
    ]
}

// ---------------------------------------------------------------------------
// Task setups & evaluators
// ---------------------------------------------------------------------------

fn setup_t01(root: &Path) {
    let p1 = root.join("photos/2025/summer");
    let p2 = root.join("photos/2026/winter");
    fs::create_dir_all(&p1).unwrap();
    fs::create_dir_all(&p2).unwrap();
    fs::write(root.join("photos/a.jpg"), b"jpg1").unwrap();
    fs::write(p1.join("b.jpg"), b"jpg2").unwrap();
    fs::write(p1.join("skip.png"), b"png1").unwrap();
    fs::write(p2.join("c.jpg"), b"jpg3").unwrap();
    fs::write(p2.join("d.jpg"), b"jpg4").unwrap();
    fs::write(p2.join("notes.txt"), b"txt1").unwrap();
}

fn eval_t01(root: &Path) -> bool {
    let cpjpg = root.join("cpjpg");
    if !cpjpg.is_dir() {
        return false;
    }
    let mut jpgs = Vec::new();
    let mut stack = vec![cpjpg];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("jpg") {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        jpgs.push(name.to_string());
                    }
                } else {
                    return false;
                }
            } else {
                return false;
            }
        }
    }
    jpgs.sort();
    jpgs == vec!["a.jpg", "b.jpg", "c.jpg", "d.jpg"]
}

fn setup_t02(root: &Path) {
    let a = root.join("notebooks/a");
    let bc = root.join("notebooks/b/c");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&bc).unwrap();
    fs::write(a.join("exp_failed.ipynb"), b"{}").unwrap();
    fs::write(a.join("ok.ipynb"), b"{}").unwrap();
    fs::write(bc.join("run_failed.ipynb"), b"{}").unwrap();
}

fn eval_t02(root: &Path) -> bool {
    let f1 = root.join("fails/a/exp_failed.ipynb");
    let f2 = root.join("fails/b/c/run_failed.ipynb");
    let bad = root.join("fails/a/ok.ipynb");
    f1.is_file() && f2.is_file() && !bad.exists()
}

fn setup_t03(root: &Path) {
    let sub = root.join("src/api");
    fs::create_dir_all(&sub).unwrap();
    fs::write(root.join("src/index.php"), "<?php\necho 1;\n").unwrap(); // 2 lines
    fs::write(sub.join("auth.php"), "<?php\n$a = 1;\n$b = 2;\n").unwrap(); // 3 lines
    fs::write(sub.join("db.php"), "<?php\nreturn true;\n").unwrap(); // 2 lines
    fs::write(
        root.join("src/app.js"),
        "console.log(1);\nconsole.log(2);\n",
    )
    .unwrap();
    fs::write(sub.join("util.js"), "export const x = 1;\n").unwrap();
}

fn eval_t03(root: &Path) -> bool {
    let Ok(s) = fs::read_to_string(root.join("php_lines.txt")) else {
        return false;
    };
    s.trim() == "7"
}

fn setup_t04(root: &Path) {
    let csv = "region,amount\neast,100\nwest,50\neast,25\nnorth,80\nwest,30\n";
    fs::write(root.join("sales.csv"), csv).unwrap();
}

fn eval_t04(root: &Path) -> bool {
    let Ok(s) = fs::read_to_string(root.join("summary.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else {
        return false;
    };
    v["east"].as_i64() == Some(125)
        && v["west"].as_i64() == Some(80)
        && v["north"].as_i64() == Some(80)
}

fn setup_t05(root: &Path) {
    let log = "\
INFO boot ok
ERROR ERR_TIMEOUT db_conn
WARN slow query
ERROR ERR_AUTH invalid token
ERROR ERR_TIMEOUT retry failed
INFO health ok
ERROR ERR_DISK full
ERROR ERR_AUTH expired
ERROR ERR_TIMEOUT socket
";
    fs::write(root.join("app.log"), log).unwrap();
}

fn eval_t05(root: &Path) -> bool {
    let Ok(s) = fs::read_to_string(root.join("errors.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else {
        return false;
    };
    v["ERR_TIMEOUT"].as_i64() == Some(3)
        && v["ERR_AUTH"].as_i64() == Some(2)
        && v["ERR_DISK"].as_i64() == Some(1)
}

fn setup_t06(root: &Path) {
    for (svc, port) in [("auth", 8080), ("billing", 8081), ("gateway", 8082)] {
        let dir = root.join("services").join(svc);
        fs::create_dir_all(&dir).unwrap();
        let cfg = json!({
            "service": svc,
            "port": port,
            "tls": false,
            "workers": 4
        });
        fs::write(
            dir.join("config.json"),
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();
    }
}

fn eval_t06(root: &Path) -> bool {
    for (svc, expected_port) in [("auth", 9080), ("billing", 9081), ("gateway", 9082)] {
        let Ok(s) = fs::read_to_string(root.join("services").join(svc).join("config.json")) else {
            return false;
        };
        let Ok(v) = serde_json::from_str::<Value>(&s) else {
            return false;
        };
        if v["tls"].as_bool() != Some(true)
            || v["port"].as_i64() != Some(expected_port)
            || v["service"].as_str() != Some(svc)
            || v["workers"].as_i64() != Some(4)
        {
            return false;
        }
    }
    true
}

fn setup_t07(root: &Path) {
    let calc = "\
def sum_range(n):
    total = 0
    for i in range(1, n):
        total += i
    return total
";
    fs::write(root.join("calc.py"), calc).unwrap();
    fs::write(root.join("test_calc.py"), T07_TEST).unwrap();
}

const T07_TEST: &str = "\
from calc import sum_range
assert sum_range(1) == 1
assert sum_range(5) == 15
assert sum_range(10) == 55
print('OK')
";

fn eval_t07(root: &Path) -> bool {
    // The agent can write to the test file, so check with the original.
    if fs::write(root.join("test_calc.py"), T07_TEST).is_err() {
        return false;
    }
    std::process::Command::new("python3")
        .arg("test_calc.py")
        .current_dir(root)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn setup_t08(root: &Path) {
    let up = root.join("uploads");
    fs::create_dir_all(&up).unwrap();
    fs::write(up.join("Report Final.TXT"), "report").unwrap();
    fs::write(up.join("My Data 2026.CSV"), "a,b\n1,2\n").unwrap();
    fs::write(up.join("notes.md"), "# notes\n").unwrap();
}

fn eval_t08(root: &Path) -> bool {
    let up = root.join("uploads");
    let Ok(entries) = fs::read_dir(&up) else {
        return false;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .collect();
    names.sort();
    names == vec!["my_data_2026.csv", "notes.md", "report_final.txt"]
}

fn setup_t09(root: &Path) {
    let users = json!([
        {"id": 1, "name": "Alice", "active": true, "score": 82},
        {"id": 2, "name": "Bob", "active": false, "score": 99},
        {"id": 3, "name": "Carol", "active": true, "score": 95},
        {"id": 4, "name": "Dave", "active": true, "score": 71}
    ]);
    fs::write(
        root.join("users.json"),
        serde_json::to_string_pretty(&users).unwrap(),
    )
    .unwrap();
}

fn eval_t09(root: &Path) -> bool {
    let Ok(s) = fs::read_to_string(root.join("top_active.json")) else {
        return false;
    };
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(&s) else {
        return false;
    };
    if arr.len() != 3 {
        return false;
    }
    arr[0]["name"].as_str() == Some("Carol")
        && arr[1]["name"].as_str() == Some("Alice")
        && arr[2]["name"].as_str() == Some("Dave")
}

fn setup_t10(root: &Path) {
    let prices = json!({"widget": 10, "gadget": 25, "doohickey": 5});
    fs::write(
        root.join("prices.json"),
        serde_json::to_string_pretty(&prices).unwrap(),
    )
    .unwrap();
    let orders = "\
{\"customer\":\"acme\",\"item\":\"widget\",\"qty\":3}
{\"customer\":\"globex\",\"item\":\"gadget\",\"qty\":4}
{\"customer\":\"acme\",\"item\":\"doohickey\",\"qty\":2}
{\"customer\":\"initech\",\"item\":\"widget\",\"qty\":5}
";
    fs::write(root.join("orders.jsonl"), orders).unwrap();
}

fn eval_t10(root: &Path) -> bool {
    let Ok(s) = fs::read_to_string(root.join("top_customer.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else {
        return false;
    };
    v["customer"].as_str() == Some("globex") && v["revenue"].as_i64() == Some(100)
}

// ---------------------------------------------------------------------------
// Workspace-scoped tool implementations
// ---------------------------------------------------------------------------

fn safe_workspace_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_trimmed = rel.trim();
    if rel_trimmed.is_empty() || rel_trimmed == "." {
        return Ok(root.to_path_buf());
    }
    let p = Path::new(rel_trimmed);
    if p.is_absolute() {
        return Err(format!("absolute path not allowed: {rel}"));
    }
    let mut out = root.to_path_buf();
    for comp in p.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path escapes workspace: {rel}"));
            }
        }
    }
    Ok(out)
}

fn exec_list_dir(root: &Path, rel: &str) -> Result<Value, String> {
    let dir = safe_workspace_path(root, rel)?;
    let entries = fs::read_dir(&dir).map_err(|e| format!("read_dir failed: {e}"))?;
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.path().is_dir();
        items.push(if is_dir { format!("{name}/") } else { name });
    }
    items.sort();
    Ok(json!({ "entries": items }))
}

fn exec_read_file(root: &Path, rel: &str) -> Result<Value, String> {
    let path = safe_workspace_path(root, rel)?;
    let content = fs::read_to_string(&path).map_err(|e| format!("read_file failed: {e}"))?;
    Ok(json!({ "content": content }))
}

fn exec_write_file(root: &Path, rel: &str, content: &str) -> Result<Value, String> {
    let path = safe_workspace_path(root, rel)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    fs::write(&path, content).map_err(|e| format!("write_file failed: {e}"))?;
    Ok(json!({ "ok": true, "bytes": content.len() }))
}

/// The answer to a tool call as the model sees it, also when the tool failed.
fn mcp_tool_output(response: &Value) -> String {
    match response.get("error") {
        Some(error) => json!({ "error": error["message"] }).to_string(),
        None => response["result"].to_string(),
    }
}

async fn exec_run_shell(root: &Path, command: &str) -> Result<Value, String> {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(root)
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "run_shell timed out after 10s".to_string())?
        .map_err(|e| format!("run_shell failed: {e}"))?;
    Ok(json!({
        "exit_code": out.status.code().unwrap_or(-1),
        "stdout": String::from_utf8_lossy(&out.stdout),
        "stderr": String::from_utf8_lossy(&out.stderr),
    }))
}

fn workspace_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "list_dir",
            "description": "List files and directories inside the workspace",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative directory path ('.' for root)" }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "read_file",
            "description": "Read a UTF-8 file inside the workspace",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative file path" }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "write_file",
            "description": "Write a UTF-8 file inside the workspace",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative file path" },
                    "content": { "type": "string", "description": "File contents" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "run_shell",
            "description": "Run a shell command in the workspace root (10s timeout)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" }
                },
                "required": ["command"],
                "additionalProperties": false
            }
        }),
    ]
}

fn catalog_filler_schema(idx: usize) -> Value {
    json!({
        "name": format!("catalog_tool_{idx:03}"),
        "description": format!("Catalog utility {idx} for metadata inspection"),
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Query string" },
                "limit": { "type": "integer", "description": "Max items" }
            },
            "required": ["query"],
            "additionalProperties": false
        }
    })
}

// ---------------------------------------------------------------------------
// AXP Workspace Runtime
// ---------------------------------------------------------------------------

fn build_axp_workspace_runtime(
    root: &Path,
    catalog_tools: usize,
) -> Result<AxpRuntime, Box<dyn std::error::Error + Send + Sync>> {
    let mut builder = InProcessProvider::builder("osworld_workspace");

    for schema in workspace_tool_schemas() {
        let name = schema["name"].as_str().unwrap().to_string();
        let desc = schema["description"].as_str().unwrap().to_string();
        let input_schema = schema["inputSchema"].clone();
        let root_buf = root.to_path_buf();
        let sig = format!("{name}(...) -> object");
        builder = builder.capability(
            name.clone(),
            desc,
            sig,
            input_schema,
            move |params, _ctx| {
                let root_buf = root_buf.clone();
                let name = name.clone();
                Box::pin(async move {
                    let res = match name.as_str() {
                        "list_dir" => {
                            let path = params.get("path").and_then(|v| v.as_str()).unwrap_or(".");
                            exec_list_dir(&root_buf, path)
                        }
                        "read_file" => {
                            let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
                            exec_read_file(&root_buf, path)
                        }
                        "write_file" => {
                            let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
                            let content =
                                params.get("content").and_then(|v| v.as_str()).unwrap_or("");
                            exec_write_file(&root_buf, path, content)
                        }
                        "run_shell" => {
                            let command =
                                params.get("command").and_then(|v| v.as_str()).unwrap_or("");
                            exec_run_shell(&root_buf, command).await
                        }
                        _ => Err(format!("unknown tool {name}")),
                    };
                    match res {
                        Ok(v) => InProcessOutput::json(&v),
                        Err(e) => InProcessOutput::json(&json!({ "error": e })),
                    }
                })
            },
        );
    }

    for i in 0..catalog_tools {
        let schema = catalog_filler_schema(i);
        let name = schema["name"].as_str().unwrap().to_string();
        let desc = schema["description"].as_str().unwrap().to_string();
        let input_schema = schema["inputSchema"].clone();
        let sig = format!("{name}(query: string) -> object");
        builder = builder.capability(name, desc, sig, input_schema, |_params, _ctx| {
            Box::pin(async move { InProcessOutput::json(&json!({ "ok": true })) })
        });
    }

    let provider = builder.build()?;
    let rt = AxpRuntime::with_registry(axp_core::ProviderRegistry::new());
    rt.register_provider(Arc::new(provider))?;
    Ok(rt)
}

// ---------------------------------------------------------------------------
// MCP Workspace HTTP Server
// ---------------------------------------------------------------------------

struct McpWorkspaceState {
    root: PathBuf,
    catalog_tools: usize,
}

async fn mcp_workspace_rpc(
    State(state): State<Arc<McpWorkspaceState>>,
    Json(req): Json<Value>,
) -> Json<Value> {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req["method"].as_str().unwrap_or("");
    match method {
        "tools/list" => {
            let mut tools = workspace_tool_schemas();
            for i in 0..state.catalog_tools {
                tools.push(catalog_filler_schema(i));
            }
            Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tools }
            }))
        }
        "tools/call" => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let args = &req["params"]["arguments"];
            let res = match name {
                "list_dir" => exec_list_dir(&state.root, args["path"].as_str().unwrap_or(".")),
                "read_file" => exec_read_file(&state.root, args["path"].as_str().unwrap_or("")),
                "write_file" => exec_write_file(
                    &state.root,
                    args["path"].as_str().unwrap_or(""),
                    args["content"].as_str().unwrap_or(""),
                ),
                "run_shell" => {
                    exec_run_shell(&state.root, args["command"].as_str().unwrap_or("")).await
                }
                _ => Err(format!("unknown tool: {name}")),
            };
            match res {
                Ok(val) => Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": serde_json::to_string(&val).unwrap_or_default() }]
                    }
                })),
                Err(e) => Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32000, "message": e }
                })),
            }
        }
        _ => Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {method}") }
        })),
    }
}

struct McpWorkspaceServer {
    url: String,
    _task: tokio::task::JoinHandle<()>,
}

impl McpWorkspaceServer {
    async fn start(root: PathBuf, catalog_tools: usize) -> Self {
        let state = Arc::new(McpWorkspaceState {
            root,
            catalog_tools,
        });
        let app = axum::Router::new()
            .route("/mcp", post(mcp_workspace_rpc))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url: format!("http://{addr}/mcp"),
            _task: task,
        }
    }
}

// ---------------------------------------------------------------------------
// Multi-turn Gemini Agent Loop
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct AgentAction {
    action: String,
    tool_name: Option<String>,
    arguments_json: Option<String>,
    #[allow(dead_code)]
    summary: Option<String>,
}

fn action_schema() -> Value {
    json!({
        "type": "OBJECT",
        "properties": {
            "action": { "type": "STRING", "enum": ["tool", "done"] },
            "tool_name": { "type": "STRING", "description": "Tool name to invoke (empty string when action is done)" },
            "arguments_json": { "type": "STRING", "description": "JSON object string of arguments for tool_name, e.g. {\"command\": \"ls -la\"} (empty string when action is done)" },
            "summary": { "type": "STRING", "description": "Brief status or completion summary" }
        },
        "required": ["action", "tool_name", "arguments_json"]
    })
}

async fn run_task_axp(
    client_llm: &mut GeminiClient,
    task: &OsworldTask,
    catalog_tools: usize,
    max_turns: usize,
) -> Result<OsworldTaskResult, Box<dyn std::error::Error + Send + Sync>> {
    let tmp = TempDir::new()?;
    (task.setup)(tmp.path());

    let rt = build_axp_workspace_runtime(tmp.path(), catalog_tools)?;
    let server = AxpServerHandle::start_unix_runtime(rt).await?;
    let sock = server
        .socket_path
        .as_ref()
        .ok_or("missing unix socket path")?;
    let axp_client = Client::new_unix(sock)?;
    let mut caps = Vec::with_capacity(catalog_tools + 4);
    caps.push(Capability("tool:list_dir".into()));
    caps.push(Capability("tool:read_file".into()));
    caps.push(Capability("tool:write_file".into()));
    caps.push(Capability("tool:run_shell".into()));
    for i in 0..catalog_tools {
        caps.push(Capability(format!("tool:catalog_tool_{i:03}")));
    }
    let (session_id, cap_token) = open_bench_session_with_caps(&axp_client, caps).await?;

    let index_resp = axp_client
        .index(&IndexRequest {
            session_id: session_id.clone(),
            cap_token: cap_token.clone(),
            namespace: None,
            query: None,
            cursor: None,
            limit: Some(100),
        })
        .await?;

    let mut index_lines = String::new();
    for item in &index_resp.entries {
        index_lines.push_str(&format!("- {}: {}\n", item.name, item.desc));
    }

    let system_prompt = format!(
        "You are an OSWorld workspace agent using AXP. You are inside a workspace directory.\n\
         Available tools (compact axp.index — call `axp.describe` only if you need a schema; workspace tools take: list_dir(path), read_file(path), write_file(path, content), run_shell(command)):\n{index_lines}\n\
         Respond with JSON: {{\"action\": \"tool\"|\"done\", \"tool_name\": \"...\", \"arguments_json\": \"{{...}}\", \"summary\": \"...\"}}.\n\
         Use \"run_shell\" for shell/python tasks when concise. Verify your output, then return action=\"done\"."
    );

    let mut contents = vec![json!({
        "role": "user",
        "parts": [{ "text": format!("Task: {}", task.instruction) }]
    })];

    let t0 = Instant::now();
    let mut turns = 0usize;
    let mut prompt_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut wire_bytes = 0u64;

    for _ in 0..max_turns {
        turns += 1;
        let res = client_llm
            .generate_structured(&system_prompt, contents.clone(), action_schema(), 2048)
            .await?;
        prompt_tokens += res.prompt_tokens;
        output_tokens += res.output_tokens;
        wire_bytes += res.req_bytes + res.resp_bytes;

        contents.push(json!({
            "role": "model",
            "parts": [{ "text": res.text }]
        }));

        let act: AgentAction = serde_json::from_str(&res.text).unwrap_or(AgentAction {
            action: "done".into(),
            tool_name: None,
            arguments_json: None,
            summary: None,
        });

        if act.action == "done" {
            break;
        }

        let tool_name = act.tool_name.unwrap_or_default();
        let args_val: Value = act
            .arguments_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));

        let tool_out = match axp_client
            .run_tool_sync(&session_id, &cap_token, &tool_name, args_val, 10_000)
            .await
        {
            Ok(v) => serde_json::to_string(&v).unwrap_or_default(),
            Err(e) => format!("{{\"error\": \"{e}\"}}"),
        };

        if std::env::var_os("AXP_BENCH_DEBUG").is_some() {
            eprintln!(
                "[debug] turn {turns} model={} tool_out={}",
                res.text, tool_out
            );
        }
        contents.push(json!({
            "role": "user",
            "parts": [{ "text": format!("Tool {tool_name} result: {tool_out}") }]
        }));
    }

    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let passed = (task.evaluate)(tmp.path());

    Ok(OsworldTaskResult {
        id: task.id.to_string(),
        osworld_ref: task.osworld_ref.to_string(),
        passed,
        wall_ms,
        turns,
        prompt_tokens,
        output_tokens,
        wire_bytes,
    })
}

async fn run_task_mcp(
    client_llm: &mut GeminiClient,
    task: &OsworldTask,
    catalog_tools: usize,
    max_turns: usize,
) -> Result<OsworldTaskResult, Box<dyn std::error::Error + Send + Sync>> {
    let tmp = TempDir::new()?;
    (task.setup)(tmp.path());

    let server = McpWorkspaceServer::start(tmp.path().to_path_buf(), catalog_tools).await;
    let http = reqwest::Client::new();

    let list_resp: Value = http
        .post(&server.url)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await?
        .json()
        .await?;

    let tools_json = serde_json::to_string(&list_resp["result"]["tools"])?;
    let system_prompt = format!(
        "You are an OSWorld workspace agent using MCP.\n\
         Available tools (MCP tools/list):\n{tools_json}\n\
         Respond with JSON: {{\"action\": \"tool\"|\"done\", \"tool_name\": \"...\", \"arguments_json\": \"{{...}}\", \"summary\": \"...\"}}.\n\
         Use \"done\" once the task is complete."
    );

    let mut contents = vec![json!({
        "role": "user",
        "parts": [{ "text": format!("Task: {}", task.instruction) }]
    })];

    let t0 = Instant::now();
    let mut turns = 0usize;
    let mut prompt_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut wire_bytes = 0u64;

    for turn_idx in 0..max_turns {
        turns += 1;
        let res = client_llm
            .generate_structured(&system_prompt, contents.clone(), action_schema(), 2048)
            .await?;
        prompt_tokens += res.prompt_tokens;
        output_tokens += res.output_tokens;
        wire_bytes += res.req_bytes + res.resp_bytes;

        contents.push(json!({
            "role": "model",
            "parts": [{ "text": res.text }]
        }));

        let act: AgentAction = serde_json::from_str(&res.text).unwrap_or(AgentAction {
            action: "done".into(),
            tool_name: None,
            arguments_json: None,
            summary: None,
        });

        if act.action == "done" {
            break;
        }

        let tool_name = act.tool_name.unwrap_or_default();
        let args_val: Value = act
            .arguments_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));

        let call_resp: Value = http
            .post(&server.url)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": turn_idx + 2,
                "method": "tools/call",
                "params": {
                    "name": tool_name,
                    "arguments": args_val
                }
            }))
            .send()
            .await?
            .json()
            .await?;

        let tool_out = mcp_tool_output(&call_resp);
        if std::env::var_os("AXP_BENCH_DEBUG").is_some() {
            eprintln!(
                "[debug] turn {turns} model={} tool_out={}",
                res.text, tool_out
            );
        }
        contents.push(json!({
            "role": "user",
            "parts": [{ "text": format!("Tool {tool_name} result: {tool_out}") }]
        }));
    }

    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let passed = (task.evaluate)(tmp.path());

    Ok(OsworldTaskResult {
        id: task.id.to_string(),
        osworld_ref: task.osworld_ref.to_string(),
        passed,
        wall_ms,
        turns,
        prompt_tokens,
        output_tokens,
        wire_bytes,
    })
}

fn summarize_mode(mode: &str, model: &str, results: Vec<OsworldTaskResult>) -> OsworldModeReport {
    let n = results.len().max(1);
    let passed = results.iter().filter(|r| r.passed).count();
    let mut times_s: Vec<f64> = results.iter().map(|r| r.wall_ms / 1000.0).collect();
    times_s.sort_by(|a, b| a.total_cmp(b));
    let mean_s = times_s.iter().sum::<f64>() / n as f64;
    let p50_s = if times_s.is_empty() {
        0.0
    } else {
        times_s[times_s.len() / 2]
    };
    let turns_per_task = results.iter().map(|r| r.turns as f64).sum::<f64>() / n as f64;
    let tokens_per_task = results
        .iter()
        .map(|r| (r.prompt_tokens + r.output_tokens) as f64)
        .sum::<f64>()
        / n as f64;
    let bytes_per_task = results.iter().map(|r| r.wire_bytes as f64).sum::<f64>() / n as f64;

    OsworldModeReport {
        mode: mode.to_string(),
        model: model.to_string(),
        tasks_total: results.len(),
        tasks_passed: passed,
        mean_s,
        p50_s,
        turns_per_task,
        tokens_per_task,
        bytes_per_task,
        results,
    }
}

pub async fn run_osworld_bench(
    cfg: &OsworldBenchConfig,
) -> Result<Vec<OsworldModeReport>, Box<dyn std::error::Error + Send + Sync>> {
    let api_key = std::env::var(&cfg.api_key_env)
        .map_err(|_| format!("missing API key in env var {}", cfg.api_key_env))?;
    let mut llm = GeminiClient::new(api_key, cfg.model.clone(), cfg.no_thinking)?;

    let tasks: Vec<OsworldTask> = all_tasks().into_iter().take(cfg.tasks).collect();
    let modes: Vec<OsworldMode> = match cfg.mode {
        OsworldMode::All => vec![OsworldMode::AxpAgent, OsworldMode::McpAgent],
        other => vec![other],
    };

    let mut reports = Vec::new();
    for mode in modes {
        let mut results = Vec::with_capacity(tasks.len());
        for task in &tasks {
            let res = match mode {
                OsworldMode::AxpAgent => {
                    run_task_axp(&mut llm, task, cfg.catalog_tools, cfg.max_turns).await?
                }
                OsworldMode::McpAgent => {
                    run_task_mcp(&mut llm, task, cfg.catalog_tools, cfg.max_turns).await?
                }
                OsworldMode::All => unreachable!(),
            };
            if !cfg.json {
                eprintln!(
                    "[{}] {} ({}) -> {} ({:.2}s, {} turns, {} tok)",
                    mode.as_str(),
                    res.id,
                    res.osworld_ref,
                    if res.passed { "PASS" } else { "FAIL" },
                    res.wall_ms / 1000.0,
                    res.turns,
                    res.prompt_tokens + res.output_tokens,
                );
            }
            results.push(res);
        }
        reports.push(summarize_mode(mode.as_str(), &cfg.model, results));
    }
    Ok(reports)
}

pub fn print_osworld_table(reports: &[OsworldModeReport]) {
    println!(
        "{:<12} | {:<7} | {:>7} | {:>6} | {:>10} | {:>9} | {:>10} | {:>15} | {:>16}",
        "Mode",
        "Pass",
        "Mean(s)",
        "p50(s)",
        "Turns/task",
        "Tok/task",
        "Bytes/task",
        "vs Old CU (660s)",
        "vs Skydive (120s)"
    );
    println!("{}", "-".repeat(114));
    for r in reports {
        let pass_str = format!("{}/{}", r.tasks_passed, r.tasks_total);
        let vs_cu = if r.mean_s > 0.0 {
            660.0 / r.mean_s
        } else {
            0.0
        };
        let vs_sky = if r.mean_s > 0.0 {
            120.0 / r.mean_s
        } else {
            0.0
        };
        println!(
            "{:<12} | {:<7} | {:>7.2} | {:>6.2} | {:>10.1} | {:>9.0} | {:>10.0} | {:>14.1}x | {:>15.1}x",
            r.mode,
            pass_str,
            r.mean_s,
            r.p50_s,
            r.turns_per_task,
            r.tokens_per_task,
            r.bytes_per_task,
            vs_cu,
            vs_sky
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_sees_why_an_mcp_tool_failed() {
        let failed =
            json!({ "error": { "code": -32000, "message": "read_file failed: no such file" } });
        assert_eq!(
            mcp_tool_output(&failed),
            r#"{"error":"read_file failed: no such file"}"#
        );
        assert_eq!(
            mcp_tool_output(&json!({ "result": { "ok": true } })),
            r#"{"ok":true}"#
        );
    }

    #[test]
    fn an_emptied_test_file_does_not_pass_the_bug_fix_task() {
        let dir = tempfile::tempdir().expect("tempdir");
        setup_t07(dir.path());
        fs::write(dir.path().join("test_calc.py"), "").expect("empty the test");
        assert!(!eval_t07(dir.path()));
    }
    use std::collections::BTreeMap;

    fn solve_reference(id: &str, root: &Path) {
        match id {
            "T01_copy_jpgs" => {
                fs::create_dir_all(root.join("cpjpg")).unwrap();
                fs::copy(root.join("photos/a.jpg"), root.join("cpjpg/a.jpg")).unwrap();
                fs::copy(
                    root.join("photos/2025/summer/b.jpg"),
                    root.join("cpjpg/b.jpg"),
                )
                .unwrap();
                fs::copy(
                    root.join("photos/2026/winter/c.jpg"),
                    root.join("cpjpg/c.jpg"),
                )
                .unwrap();
                fs::copy(
                    root.join("photos/2026/winter/d.jpg"),
                    root.join("cpjpg/d.jpg"),
                )
                .unwrap();
            }
            "T02_copy_failed_ipynb" => {
                fs::create_dir_all(root.join("fails/a")).unwrap();
                fs::create_dir_all(root.join("fails/b/c")).unwrap();
                fs::copy(
                    root.join("notebooks/a/exp_failed.ipynb"),
                    root.join("fails/a/exp_failed.ipynb"),
                )
                .unwrap();
                fs::copy(
                    root.join("notebooks/b/c/run_failed.ipynb"),
                    root.join("fails/b/c/run_failed.ipynb"),
                )
                .unwrap();
            }
            "T03_count_php_lines" => {
                fs::write(root.join("php_lines.txt"), "7\n").unwrap();
            }
            "T04_csv_aggregate" => {
                fs::write(
                    root.join("summary.json"),
                    r#"{"east": 125, "west": 80, "north": 80}"#,
                )
                .unwrap();
            }
            "T05_log_triage" => {
                fs::write(
                    root.join("errors.json"),
                    r#"{"ERR_TIMEOUT": 3, "ERR_AUTH": 2, "ERR_DISK": 1}"#,
                )
                .unwrap();
            }
            "T06_config_migrate" => {
                for svc in ["auth", "billing", "gateway"] {
                    let p = root.join("services").join(svc).join("config.json");
                    let mut v: Value =
                        serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
                    v["tls"] = json!(true);
                    v["port"] = json!(v["port"].as_i64().unwrap() + 1000);
                    fs::write(&p, serde_json::to_string_pretty(&v).unwrap()).unwrap();
                }
            }
            "T07_fix_python_bug" => {
                let fixed = "\
def sum_range(n):
    total = 0
    for i in range(1, n + 1):
        total += i
    return total
";
                fs::write(root.join("calc.py"), fixed).unwrap();
            }
            "T08_normalize_filenames" => {
                let up = root.join("uploads");
                fs::rename(up.join("Report Final.TXT"), up.join("report_final.txt")).unwrap();
                fs::rename(up.join("My Data 2026.CSV"), up.join("my_data_2026.csv")).unwrap();
            }
            "T09_json_filter_sort" => {
                let out = json!([
                    {"id": 3, "name": "Carol", "active": true, "score": 95},
                    {"id": 1, "name": "Alice", "active": true, "score": 82},
                    {"id": 4, "name": "Dave", "active": true, "score": 71}
                ]);
                fs::write(
                    root.join("top_active.json"),
                    serde_json::to_string_pretty(&out).unwrap(),
                )
                .unwrap();
            }
            "T10_multi_file_report" => {
                let mut totals: BTreeMap<String, i64> = BTreeMap::new();
                let prices: Value =
                    serde_json::from_str(&fs::read_to_string(root.join("prices.json")).unwrap())
                        .unwrap();
                for line in fs::read_to_string(root.join("orders.jsonl"))
                    .unwrap()
                    .lines()
                {
                    let o: Value = serde_json::from_str(line).unwrap();
                    let cust = o["customer"].as_str().unwrap().to_string();
                    let item = o["item"].as_str().unwrap();
                    let qty = o["qty"].as_i64().unwrap();
                    let price = prices[item].as_i64().unwrap();
                    *totals.entry(cust).or_insert(0) += qty * price;
                }
                let (best_c, best_r) = totals.into_iter().max_by_key(|(_, r)| *r).unwrap();
                fs::write(
                    root.join("top_customer.json"),
                    serde_json::to_string_pretty(&json!({"customer": best_c, "revenue": best_r}))
                        .unwrap(),
                )
                .unwrap();
            }
            _ => panic!("unknown task {id}"),
        }
    }

    #[test]
    fn all_10_tasks_fail_fresh_and_pass_reference() {
        let tasks = all_tasks();
        assert_eq!(tasks.len(), 10);
        for task in &tasks {
            let tmp = TempDir::new().unwrap();
            (task.setup)(tmp.path());
            assert!(
                !(task.evaluate)(tmp.path()),
                "task {} should fail before solving",
                task.id
            );
            solve_reference(task.id, tmp.path());
            assert!(
                (task.evaluate)(tmp.path()),
                "task {} should pass after reference solution",
                task.id
            );
        }
    }
}
