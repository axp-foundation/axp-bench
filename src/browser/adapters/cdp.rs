//! Pure-Rust Chrome DevTools Protocol (CDP) WebSocket adapter.
//!
//! Launches a headless Chromium/Chrome binary with a temporary profile directory,
//! discovers its DevTools WebSocket endpoint from stderr, attaches the process
//! tree to a per-trial Linux cgroup v2 when writable (falling back honestly to
//! direct `/proc/<pid>/smaps_rollup` sampling), and runs deterministic `B01`-`B03`
//! fixture scripts over CDP.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::browser::cgroup::{
    TrialCgroup, discover_writable_cgroup_parent, integrate_mib_seconds, parse_smaps_rollup,
};
use crate::browser::portal::{B01_TARGET_SKU, B02_TARGET_RECORD_ID};

use super::types::{
    AdapterError, BoxFuture, BrowserAdapter, LifecycleTimings, TrialOutcome, TrialRequest,
    WireCounters,
};
use super::ws::{WsClient, parse_ws_url};

const DEVTOOLS_PREFIX: &str = "DevTools listening on ";
const BYTES_PER_MIB: f64 = 1_048_576.0;
const KIB_PER_MIB: f64 = 1024.0;
const STARTUP_TIMEOUT_SECS: u64 = 15;

/// Extracts the `ws://...` DevTools URL from a Chrome stderr line.
pub fn parse_devtools_ws_url(line: &str) -> Option<String> {
    let idx = line.find(DEVTOOLS_PREFIX)?;
    let url = line[idx + DEVTOOLS_PREFIX.len()..].trim();
    if url.starts_with("ws://") {
        Some(url.to_owned())
    } else {
        None
    }
}

/// Builds the standard headless Chrome CLI flags for a benchmark trial.
pub fn build_chrome_args(user_data_dir: &Path, width: u32, height: u32) -> Vec<String> {
    vec![
        "--headless=new".to_owned(),
        "--remote-debugging-port=0".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-gpu".to_owned(),
        "--disable-dev-shm-usage".to_owned(),
        "--disable-background-networking".to_owned(),
        "--disable-component-update".to_owned(),
        "--disable-extensions".to_owned(),
        "--disable-sync".to_owned(),
        "--disable-default-apps".to_owned(),
        "--disable-breakpad".to_owned(),
        "--password-store=basic".to_owned(),
        "--use-mock-keychain".to_owned(),
        format!("--window-size={width},{height}"),
        format!("--user-data-dir={}", user_data_dir.display()),
        "about:blank".to_owned(),
    ]
}

/// Encodes a single CDP JSON-RPC request frame payload.
pub fn build_cdp_request(id: u64, method: &str, params: Value) -> String {
    json!({
        "id": id,
        "method": method,
        "params": params,
    })
    .to_string()
}

/// Parses a raw CDP WebSocket JSON message, returning `Some(result)` for `expected_id`.
///
/// Events (messages without `id`) and responses for other IDs return `Ok(None)`.
pub fn parse_cdp_response(raw: &str, expected_id: u64) -> Result<Option<Value>, AdapterError> {
    let msg: Value = serde_json::from_str(raw)?;
    let Some(msg_id) = msg.get("id").and_then(Value::as_u64) else {
        return Ok(None);
    };
    if msg_id != expected_id {
        return Ok(None);
    }
    if let Some(err) = msg.get("error") {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown CDP error")
            .to_owned();
        return Err(AdapterError::CdpRemote { code, message });
    }
    Ok(Some(msg.get("result").cloned().unwrap_or(Value::Null)))
}

/// Extracts `webSocketDebuggerUrl` from a `/json/new` target response body.
pub fn parse_target_ws_url(json_body: &str) -> Result<String, AdapterError> {
    let value: Value = serde_json::from_str(json_body)?;
    value
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            AdapterError::Protocol(format!(
                "missing webSocketDebuggerUrl in /json/new response: {json_body}"
            ))
        })
}

/// Pure-Rust CDP WebSocket adapter targeting Chrome/Chromium binaries.
#[derive(Debug, Clone)]
pub struct CdpAdapter {
    id: String,
    binary: PathBuf,
    extra_args: Vec<String>,
    http_client: Option<reqwest::Client>,
}

impl CdpAdapter {
    /// Creates a new CDP adapter for `baseline_id` launching `binary`.
    pub fn new(baseline_id: impl Into<String>, binary: impl Into<PathBuf>) -> Self {
        Self {
            id: baseline_id.into(),
            binary: binary.into(),
            extra_args: Vec::new(),
            http_client: reqwest::Client::builder().no_proxy().build().ok(),
        }
    }

    /// Appends extra command-line arguments passed to the browser binary.
    pub fn with_extra_args(mut self, args: Vec<String>) -> Self {
        self.extra_args = args;
        self
    }

    async fn execute_trial(&self, req: &TrialRequest) -> Result<TrialOutcome, AdapterError> {
        let timeout = Duration::from_millis(req.timeout_ms.max(1_000));
        let binary = req.binary_path.as_deref().unwrap_or(&self.binary);

        let profile_dir = TempDir::new()?;
        let mem_cap_bytes = req.memory_cap_mib.saturating_mul(1_048_576);
        let cgroup = discover_writable_cgroup_parent().and_then(|parent| {
            TrialCgroup::create(
                &parent,
                &format!("{}-s{}", req.baseline, req.seed),
                req.repetition as u64,
                Some(mem_cap_bytes),
                None,
            )
            .ok()
        });

        let t_total = Instant::now();
        let mut args =
            build_chrome_args(profile_dir.path(), req.viewport_width, req.viewport_height);
        args.extend(self.extra_args.iter().cloned());

        let child = Command::new(binary)
            .args(&args)
            .env("DBUS_SESSION_BUS_ADDRESS", "/dev/null")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| AdapterError::Spawn(format!("{}: {e}", binary.display())))?;

        let pid = child.id();
        let cgroup_isolated = match (cgroup.as_ref(), pid) {
            (Some(cg), Some(p)) => cg.attach_pid(p).is_ok(),
            _ => false,
        };

        let mut guard = ChromeProcessGuard {
            child: Some(child),
            cgroup,
            profile_dir: Some(profile_dir),
            stderr_drain: None,
            cgroup_isolated,
        };

        let startup_timeout = timeout.min(Duration::from_secs(STARTUP_TIMEOUT_SECS));
        let browser_ws_url = match read_devtools_url(&mut guard, startup_timeout).await {
            Ok(url) => url,
            Err(err) => {
                guard.shutdown().await;
                return Err(err);
            }
        };
        let cold_start_ms = t_total.elapsed().as_secs_f64() * 1000.0;

        let mut mem_samples: Vec<(u64, u64)> = Vec::new();
        let mut peak_bytes: u64 = 0;
        let mut pss_kib: u64 = 0;
        let mut oom_events: u64 = 0;

        record_memory_snapshot(
            &guard,
            pid,
            0,
            &mut mem_samples,
            &mut peak_bytes,
            &mut pss_kib,
            &mut oom_events,
        );

        let client = match &self.http_client {
            Some(c) => c.clone(),
            None => match reqwest::Client::builder().no_proxy().build() {
                Ok(c) => c,
                Err(err) => {
                    guard.shutdown().await;
                    return Err(err.into());
                }
            },
        };
        let page_ws_url = match open_new_target(&client, &browser_ws_url).await {
            Ok(url) => url,
            Err(err) => {
                guard.shutdown().await;
                return Err(err);
            }
        };

        let mut session = match CdpSession::connect(&page_ws_url, timeout).await {
            Ok(s) => s,
            Err(err) => {
                guard.shutdown().await;
                return Err(err);
            }
        };

        let run_result = {
            let mut sampler = tokio::time::interval(Duration::from_millis(50));
            sampler.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            sampler.tick().await;
            let fixture_fut = run_fixture_over_cdp(&mut session, req);
            tokio::pin!(fixture_fut);
            loop {
                tokio::select! {
                    biased;
                    res = &mut fixture_fut => break res,
                    _ = sampler.tick() => {
                        let elapsed_ms = t_total.elapsed().as_millis() as u64;
                        record_memory_snapshot(
                            &guard,
                            pid,
                            elapsed_ms,
                            &mut mem_samples,
                            &mut peak_bytes,
                            &mut pss_kib,
                            &mut oom_events,
                        );
                    }
                }
            }
        };
        let elapsed_ms = t_total.elapsed().as_millis() as u64;
        record_memory_snapshot(
            &guard,
            pid,
            elapsed_ms,
            &mut mem_samples,
            &mut peak_bytes,
            &mut pss_kib,
            &mut oom_events,
        );

        let wire = session.wire;
        let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
        let mib_seconds = integrate_mib_seconds(&mem_samples);
        let peak_mib = if guard.cgroup_isolated && peak_bytes > 0 {
            (peak_bytes as f64) / BYTES_PER_MIB
        } else {
            (pss_kib as f64) / KIB_PER_MIB
        };

        guard.shutdown().await;

        match run_result {
            Ok((nav_to_ready_ms, action_ms)) => Ok(TrialOutcome {
                supported: true,
                cgroup_isolated,
                timings: LifecycleTimings {
                    cold_start_ms,
                    nav_to_ready_ms,
                    action_ms,
                    total_ms,
                },
                wire,
                mib_seconds,
                peak_mib,
                pss_kib,
                oom_events,
                error: None,
            }),
            Err(AdapterError::Unsupported(reason)) => Ok(TrialOutcome {
                supported: false,
                cgroup_isolated,
                timings: LifecycleTimings {
                    cold_start_ms,
                    nav_to_ready_ms: 0.0,
                    action_ms: 0.0,
                    total_ms,
                },
                wire,
                mib_seconds,
                peak_mib,
                pss_kib,
                oom_events,
                error: Some(reason),
            }),
            Err(err) => Ok(TrialOutcome {
                supported: true,
                cgroup_isolated,
                timings: LifecycleTimings {
                    cold_start_ms,
                    nav_to_ready_ms: 0.0,
                    action_ms: 0.0,
                    total_ms,
                },
                wire,
                mib_seconds,
                peak_mib,
                pss_kib,
                oom_events,
                error: Some(err.to_string()),
            }),
        }
    }
}

impl BrowserAdapter for CdpAdapter {
    fn id(&self) -> &str {
        &self.id
    }

    fn run_trial<'a>(
        &'a self,
        req: &'a TrialRequest,
    ) -> BoxFuture<'a, Result<TrialOutcome, AdapterError>> {
        Box::pin(self.execute_trial(req))
    }
}

struct ChromeProcessGuard {
    child: Option<Child>,
    cgroup: Option<TrialCgroup>,
    profile_dir: Option<TempDir>,
    stderr_drain: Option<tokio::task::JoinHandle<()>>,
    cgroup_isolated: bool,
}

impl ChromeProcessGuard {
    async fn shutdown(&mut self) {
        if let Some(handle) = self.stderr_drain.take() {
            handle.abort();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        }
        if let Some(cg) = self.cgroup.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = cg.kill_and_remove();
            })
            .await;
        }
        let _ = self.profile_dir.take();
    }
}

impl Drop for ChromeProcessGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.stderr_drain.take() {
            handle.abort();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
        if let Some(cg) = self.cgroup.take() {
            let _ = cg.kill_and_remove();
        }
        let _ = self.profile_dir.take();
    }
}

async fn read_devtools_url(
    guard: &mut ChromeProcessGuard,
    timeout: Duration,
) -> Result<String, AdapterError> {
    let stderr = guard
        .child
        .as_mut()
        .and_then(|c| c.stderr.take())
        .ok_or_else(|| AdapterError::Spawn("missing child stderr pipe".to_owned()))?;
    let mut lines = BufReader::new(stderr).lines();

    let found = tokio::time::timeout(timeout, async {
        while let Some(line) = lines.next_line().await? {
            if let Some(url) = parse_devtools_ws_url(&line) {
                return Ok::<Option<String>, std::io::Error>(Some(url));
            }
        }
        Ok(None)
    })
    .await
    .map_err(|_| AdapterError::Timeout("timed out waiting for DevTools ws:// URL".to_owned()))?
    .map_err(AdapterError::Io)?
    .ok_or_else(|| AdapterError::Spawn("Chrome exited before emitting DevTools URL".to_owned()))?;

    // Drain remaining stderr in background so Chrome never blocks on a full pipe.
    guard.stderr_drain = Some(tokio::spawn(async move {
        while let Ok(Some(_)) = lines.next_line().await {}
    }));

    Ok(found)
}

async fn open_new_target(
    client: &reqwest::Client,
    browser_ws_url: &str,
) -> Result<String, AdapterError> {
    let ep = parse_ws_url(browser_ws_url)?;
    let endpoint = format!("http://{}/json/new?about:blank", ep.socket_addr());

    let resp = client.put(&endpoint).send().await?;
    let resp = if resp.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED {
        client.get(&endpoint).send().await?
    } else {
        resp
    };
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(AdapterError::Protocol(format!(
            "/json/new returned HTTP {status}: {body}"
        )));
    }
    parse_target_ws_url(&body)
}

fn record_memory_snapshot(
    guard: &ChromeProcessGuard,
    pid: Option<u32>,
    timestamp_ms: u64,
    samples: &mut Vec<(u64, u64)>,
    peak_bytes: &mut u64,
    pss_kib: &mut u64,
    oom_events: &mut u64,
) {
    if guard.cgroup_isolated
        && let Some(ref cg) = guard.cgroup
    {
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

struct CdpSession {
    ws: WsClient,
    next_id: u64,
    wire: WireCounters,
    timeout: Duration,
}

impl CdpSession {
    async fn connect(url: &str, timeout: Duration) -> Result<Self, AdapterError> {
        let (ws, sent, received) = tokio::time::timeout(timeout, WsClient::connect(url))
            .await
            .map_err(|_| {
                AdapterError::Timeout("timed out connecting to CDP WebSocket".to_owned())
            })??;
        Ok(Self {
            ws,
            next_id: 1,
            wire: WireCounters {
                wire_bytes_sent: sent,
                wire_bytes_received: received,
            },
            timeout,
        })
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, AdapterError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let payload = build_cdp_request(id, method, params);
        let sent = self.ws.send_text(&payload).await?;
        self.wire.wire_bytes_sent = self.wire.wire_bytes_sent.saturating_add(sent);

        let method_owned = method.to_owned();
        tokio::time::timeout(self.timeout, async {
            loop {
                let (raw, extra_sent, received) = self.ws.recv_text().await?;
                self.wire.wire_bytes_sent = self.wire.wire_bytes_sent.saturating_add(extra_sent);
                self.wire.wire_bytes_received =
                    self.wire.wire_bytes_received.saturating_add(received);
                if let Some(result) = parse_cdp_response(&raw, id)? {
                    return Ok(result);
                }
            }
        })
        .await
        .map_err(|_| AdapterError::Timeout(format!("CDP call '{method_owned}' timed out")))?
    }

    async fn eval_value(
        &mut self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, AdapterError> {
        let result = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": await_promise,
                }),
            )
            .await?;
        if let Some(exception) = result.get("exceptionDetails") {
            return Err(AdapterError::Protocol(format!(
                "JS evaluation exception: {exception}"
            )));
        }
        Ok(result
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn wait_for_ready(&mut self, ready_expr: &str) -> Result<(), AdapterError> {
        let deadline = Instant::now() + self.timeout;
        loop {
            let ready = self.eval_value(ready_expr, false).await?;
            if ready.as_bool() == Some(true) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(AdapterError::Timeout(format!(
                    "page did not reach ready state: {ready_expr}"
                )));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

async fn run_fixture_over_cdp(
    session: &mut CdpSession,
    req: &TrialRequest,
) -> Result<(f64, f64), AdapterError> {
    session.call("Page.enable", json!({})).await?;
    session.call("Runtime.enable", json!({})).await?;

    let base = req.portal_base_url.trim_end_matches('/');
    match req.fixture.as_str() {
        "B01" => run_b01(session, base).await,
        "B02" => run_b02(session, base).await,
        "B03" => run_b03(session, base).await,
        other => Err(AdapterError::Unsupported(format!(
            "fixture '{other}' is not supported by CdpAdapter"
        ))),
    }
}

async fn run_b01(session: &mut CdpSession, base: &str) -> Result<(f64, f64), AdapterError> {
    let t_nav = Instant::now();
    session
        .call("Page.navigate", json!({ "url": format!("{base}/b01") }))
        .await?;
    session
        .wait_for_ready(
            "document.readyState === 'complete' && Boolean(document.querySelector('#catalog'))",
        )
        .await?;
    let nav_to_ready_ms = t_nav.elapsed().as_secs_f64() * 1000.0;

    let t_action = Instant::now();
    let js = format!(
        "(async () => {{\
           const row = document.querySelector('tr[data-sku=\"{B01_TARGET_SKU}\"]');\
           if (!row) return {{ ok: false, reason: 'target row missing' }};\
           const sku = row.getAttribute('data-sku');\
           const price = row.children[3] ? row.children[3].textContent : '';\
           const resp = await fetch('/b01/row/' + encodeURIComponent(sku));\
           const data = await resp.json();\
           return {{ ok: resp.ok && data.sku === sku, sku, price, api_price: data.price_display }};\
         }})()"
    );
    let value = session.eval_value(&js, true).await?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(AdapterError::Protocol(format!(
            "B01 lookup failed: {value}"
        )));
    }
    let action_ms = t_action.elapsed().as_secs_f64() * 1000.0;
    Ok((nav_to_ready_ms, action_ms))
}

async fn run_b02(session: &mut CdpSession, base: &str) -> Result<(f64, f64), AdapterError> {
    let t_nav = Instant::now();
    session
        .call("Page.navigate", json!({ "url": format!("{base}/b02") }))
        .await?;
    session
        .wait_for_ready(
            "document.readyState === 'complete' && Boolean(document.querySelector('#docs'))",
        )
        .await?;
    let nav_to_ready_ms = t_nav.elapsed().as_secs_f64() * 1000.0;

    let t_action = Instant::now();
    let reorder_js = format!(
        "(async () => {{\
           const r = await fetch('/b02/reorder', {{ method: 'POST' }});\
           if (!r.ok) return {{ ok: false }};\
           const payload = await r.json();\
           const tbody = document.querySelector('#docs tbody');\
           if (tbody && Array.isArray(payload.rows)) {{\
             tbody.innerHTML = '';\
             for (const row of payload.rows) {{\
               const tr = document.createElement('tr');\
               tr.setAttribute('data-record-id', row.record_id);\
               tr.setAttribute('data-revision-token', row.revision_token);\
               tr.setAttribute('data-order', String(row.display_order));\
               const tdLabel = document.createElement('td');\
               tdLabel.textContent = row.label;\
               const tdBtn = document.createElement('td');\
               const btn = document.createElement('button');\
               btn.type = 'button';\
               btn.setAttribute('data-action', 'download-step');\
               btn.textContent = row.action_label;\
               tdBtn.appendChild(btn);\
               tr.appendChild(tdLabel);\
               tr.appendChild(tdBtn);\
               tbody.appendChild(tr);\
             }}\
           }}\
           const targetRow = document.querySelector('tr[data-record-id=\"{B02_TARGET_RECORD_ID}\"]');\
           if (!targetRow) return {{ ok: false }};\
           const btn = targetRow.querySelector('button[data-action=\"download-step\"]');\
           if (!btn) return {{ ok: false }};\
           btn.scrollIntoView({{ block: 'center' }});\
           const rect = btn.getBoundingClientRect();\
           return {{\
             ok: true,\
             record_id: targetRow.getAttribute('data-record-id'),\
             revision_token: targetRow.getAttribute('data-revision-token'),\
             x: rect.left + rect.width / 2,\
             y: rect.top + rect.height / 2\
           }};\
         }})()"
    );
    let target = session.eval_value(&reorder_js, true).await?;
    if target.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(AdapterError::Protocol(format!(
            "B02 reorder/locate failed: {target}"
        )));
    }
    let record_id = target
        .get("record_id")
        .and_then(Value::as_str)
        .unwrap_or(B02_TARGET_RECORD_ID);
    let revision_token = target
        .get("revision_token")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::Protocol("B02 missing revision_token".to_owned()))?;
    let x = target.get("x").and_then(Value::as_f64).unwrap_or(0.0);
    let y = target.get("y").and_then(Value::as_f64).unwrap_or(0.0);

    session
        .call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )
        .await?;
    session
        .call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )
        .await?;

    let action_js = format!(
        "(async () => {{\
           const resp = await fetch('/b02/action', {{\
             method: 'POST',\
             headers: {{ 'content-type': 'application/json' }},\
             body: JSON.stringify({{ record_id: {rec}, revision_token: {rev} }})\
           }});\
           return {{ ok: resp.ok, status: resp.status }};\
         }})()",
        rec = serde_json::to_string(record_id)?,
        rev = serde_json::to_string(revision_token)?,
    );
    let res = session.eval_value(&action_js, true).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(AdapterError::Protocol(format!(
            "B02 action request returned non-OK: {res}"
        )));
    }
    let action_ms = t_action.elapsed().as_secs_f64() * 1000.0;
    Ok((nav_to_ready_ms, action_ms))
}

async fn run_b03(session: &mut CdpSession, base: &str) -> Result<(f64, f64), AdapterError> {
    let t_nav = Instant::now();
    session
        .call("Page.navigate", json!({ "url": format!("{base}/b03") }))
        .await?;
    session
        .wait_for_ready(
            "document.readyState === 'complete' && Boolean(document.querySelector('#supplier-form'))",
        )
        .await?;
    let nav_to_ready_ms = t_nav.elapsed().as_secs_f64() * 1000.0;

    let t_action = Instant::now();
    let expected = session
        .eval_value(
            "({ malay: document.getElementById('supplier-name').dataset.expected || '', \
                english: document.getElementById('notes').dataset.expected || '' })",
            false,
        )
        .await?;
    let malay = expected
        .get("malay")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::Protocol("B03 missing Malay expected text".to_owned()))?;
    let english = expected
        .get("english")
        .and_then(Value::as_str)
        .ok_or_else(|| AdapterError::Protocol("B03 missing English expected text".to_owned()))?;

    session
        .eval_value(
            "document.getElementById('supplier-name').focus(); true",
            false,
        )
        .await?;

    let partial = "Pembekal Ketepatan";
    let partial_len = partial.chars().count();
    let malay_len = malay.chars().count();
    session
        .call(
            "Input.imeSetComposition",
            json!({ "text": partial, "selectionStart": partial_len, "selectionEnd": partial_len }),
        )
        .await?;
    session
        .call(
            "Input.imeSetComposition",
            json!({ "text": malay, "selectionStart": malay_len, "selectionEnd": malay_len }),
        )
        .await?;
    session
        .call("Input.insertText", json!({ "text": malay }))
        .await?;

    session
        .eval_value("document.getElementById('notes').focus(); true", false)
        .await?;
    session
        .call("Input.insertText", json!({ "text": english }))
        .await?;

    let submit_js = "(async () => {\
        const nameEl = document.getElementById('supplier-name');\
        const notesEl = document.getElementById('notes');\
        const resp = await fetch('/b03/submit', {\
          method: 'POST',\
          headers: { 'content-type': 'application/json' },\
          body: JSON.stringify({\
            supplier_name: nameEl.value,\
            notes: notesEl.value,\
            locale: 'ms-MY',\
            events: window.__imeTrace || [],\
            cancelled: Boolean(window.__imeCancelled)\
          })\
        });\
        return { ok: resp.ok, status: resp.status };\
      })()";
    let res = session.eval_value(submit_js, true).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(AdapterError::Protocol(format!(
            "B03 submit returned non-OK: {res}"
        )));
    }
    let action_ms = t_action.elapsed().as_secs_f64() * 1000.0;
    Ok((nav_to_ready_ms, action_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_devtools_ws_url_extracts_valid_url() {
        let line = "DevTools listening on ws://127.0.0.1:41235/devtools/browser/9f3c-1234\n";
        assert_eq!(
            parse_devtools_ws_url(line),
            Some("ws://127.0.0.1:41235/devtools/browser/9f3c-1234".to_owned())
        );
        assert_eq!(parse_devtools_ws_url("[INFO] Chrome started"), None);
        assert_eq!(
            parse_devtools_ws_url("DevTools listening on http://127.0.0.1:9222"),
            None
        );
    }

    #[test]
    fn cdp_request_and_response_framing() {
        let req = build_cdp_request(7, "Page.navigate", json!({ "url": "http://127.0.0.1/b01" }));
        let parsed: Value = serde_json::from_str(&req).unwrap();
        assert_eq!(parsed["id"], 7);
        assert_eq!(parsed["method"], "Page.navigate");
        assert_eq!(parsed["params"]["url"], "http://127.0.0.1/b01");

        // Event message (no id) returns Ok(None).
        let ev = r#"{"method":"Page.loadEventFired","params":{"timestamp":12.3}}"#;
        assert_eq!(parse_cdp_response(ev, 7).unwrap(), None);

        // Other id returns Ok(None).
        let other = r#"{"id":6,"result":{}}"#;
        assert_eq!(parse_cdp_response(other, 7).unwrap(), None);

        // Matching id returns result.
        let ok = r#"{"id":7,"result":{"frameId":"F1"}}"#;
        assert_eq!(
            parse_cdp_response(ok, 7).unwrap(),
            Some(json!({ "frameId": "F1" }))
        );

        // Matching id with error returns CdpRemote.
        let err_json = r#"{"id":7,"error":{"code":-32000,"message":"Target closed"}}"#;
        let err = parse_cdp_response(err_json, 7).unwrap_err();
        assert!(matches!(
            err,
            AdapterError::CdpRemote { code: -32000, ref message } if message == "Target closed"
        ));
    }

    #[test]
    fn parse_target_ws_url_reads_field_or_errors() {
        let body = r#"{"id":"1","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/1"}"#;
        assert_eq!(
            parse_target_ws_url(body).unwrap(),
            "ws://127.0.0.1:9222/devtools/page/1"
        );
        assert!(parse_target_ws_url(r#"{"id":"1"}"#).is_err());
    }

    #[test]
    fn build_chrome_args_contains_required_flags() {
        let args = build_chrome_args(Path::new("/tmp/prof"), 1280, 720);
        assert!(args.iter().any(|a| a == "--headless=new"));
        assert!(args.iter().any(|a| a == "--remote-debugging-port=0"));
        assert!(args.iter().any(|a| a == "--user-data-dir=/tmp/prof"));
        assert!(args.iter().any(|a| a == "--window-size=1280,720"));
    }
}
