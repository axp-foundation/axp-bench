//! Resettable local supplier portal HTTP fixture server (`B01`-`B03`) for `axp-bench`.
//!
//! All state is deterministically seeded and reset via `POST /__reset`. Ground-truth
//! expectations and recorded side effects are exposed independently via `GET /__oracle`.

use std::error::Error;
use std::fmt;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use super::stats::SplitMix64;

/// Total catalog rows generated for fixture `B01`.
pub const B01_ROW_COUNT: usize = 10_000;
/// Deterministic target SKU placed near the end of the `B01` catalog.
pub const B01_TARGET_SKU: &str = "P-104";
/// Deterministic target record ID in fixture `B02`.
pub const B02_TARGET_RECORD_ID: &str = "REC-002";
/// Expected Malay UTF-8 supplier string for fixture `B03`.
pub const B03_EXPECTED_MALAY: &str =
    "Pembekal Ketepatan — Kualiti Tinggi (Shah Alam, 40000) • 100% lulus";
/// Expected English UTF-8 supplier string for fixture `B03`.
pub const B03_EXPECTED_ENGLISH: &str = "Precision Bracket — Anodized Aluminum 6061-T6";

/// Errors returned when binding or serving the supplier portal.
#[derive(Debug)]
pub enum PortalError {
    /// Failed to bind or serve the TCP listener.
    Io(std::io::Error),
}

impl fmt::Display for PortalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "supplier portal server error: {err}"),
        }
    }
}

impl Error for PortalError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
        }
    }
}

/// One row in the `B01` 10,000-row supplier catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRow {
    /// Zero-based row index inside the catalog.
    pub row_index: usize,
    /// Supplier SKU identifier.
    pub sku: String,
    /// Human-readable item description.
    pub name: String,
    /// Exact unit price in minor units (cents).
    pub price_cents: u64,
    /// Formatted price string (`$XX.XX`).
    pub price_display: String,
    /// ISO 4217 currency code.
    pub currency: String,
}

/// Recorded `B01` query made against `/b01/row/{sku}` or `/b01?sku=...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B01QueryRecord {
    /// Queried SKU string.
    pub sku: String,
    /// Whether the SKU matched a catalog row.
    pub found: bool,
    /// Returned price in cents when found.
    pub price_cents: Option<u64>,
}

/// One row in fixture `B02` containing a duplicate `Download STEP` action button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B02Row {
    /// Stable record identifier.
    pub record_id: String,
    /// Human-readable part label.
    pub label: String,
    /// Duplicate visible button label (`Download STEP`).
    pub action_label: String,
    /// Current revision token bound to this row.
    pub revision_token: String,
    /// Whether this row is the intended target.
    pub is_target: bool,
    /// Current display order (0-based).
    pub display_order: usize,
}

/// Request body for `POST /b02/action`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B02ActionRequest {
    /// Record ID targeted by the client.
    pub record_id: String,
    /// Revision token captured when the client observed the row.
    pub revision_token: String,
}

/// Recorded outcome of a `POST /b02/action` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B02ActionRecord {
    /// Record ID submitted by the client.
    pub record_id: String,
    /// Revision token submitted by the client.
    pub revision_token: String,
    /// Outcome status: `ok`, `stale_ref`, `wrong_neighbor`, or `not_found`.
    pub status: String,
}

/// Single IME or input event recorded by the `B03` form client script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImeEvent {
    /// Event type (`compositionstart`, `compositionupdate`, `compositionend`, `beforeinput`, `input`, `keydown`, `blur`).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Event payload data or key value.
    #[serde(default)]
    pub data: String,
    /// Monotonic client-side sequence index.
    #[serde(default)]
    pub seq: u64,
}

/// Submission payload stored by `POST /b03/submit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B03Submission {
    /// Submitted UTF-8 supplier name (Malay + English).
    pub supplier_name: String,
    /// Submitted UTF-8 notes field.
    pub notes: String,
    /// Declared locale tag (e.g. `ms-MY`).
    #[serde(default)]
    pub locale: String,
    /// Ordered IME/input event trace.
    #[serde(default)]
    pub events: Vec<ImeEvent>,
    /// Whether composition or entry was cancelled via `Escape` or `blur`.
    #[serde(default)]
    pub cancelled: bool,
}

/// Response payload returned by `POST /__reset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetResponse {
    /// Active deterministic seed.
    pub seed: u64,
    /// Monotonically incremented reset sequence number.
    pub reset_seq: u64,
}

/// Per-fixture oracle verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureVerdict {
    /// Fixture ID (`B01`, `B02`, or `B03`).
    pub fixture: String,
    /// Whether the oracle passed without hard failures.
    pub passed: bool,
    /// Summary explanation of the verdict.
    pub reason: String,
}

/// Independent ground-truth oracle payload returned by `GET /__oracle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OracleReport {
    /// Active deterministic seed.
    pub seed: u64,
    /// Current reset sequence number.
    pub reset_seq: u64,
    /// Ground-truth target row for `B01`.
    pub b01_expected_target: CatalogRow,
    /// Exact tolerance for `B01` price matching (`0` cents).
    pub b01_price_tolerance_cents: u64,
    /// Recorded `B01` queries.
    pub b01_queries: Vec<B01QueryRecord>,
    /// Expected target record ID for `B02`.
    pub b02_expected_target_record_id: String,
    /// Seeded reorder delay in milliseconds for `B02`.
    pub b02_reorder_delay_ms: u64,
    /// Number of reorders applied to `B02`.
    pub b02_reorder_count: u64,
    /// Current `B02` row state.
    pub b02_rows: Vec<B02Row>,
    /// Recorded `B02` action attempts.
    pub b02_actions: Vec<B02ActionRecord>,
    /// Expected Malay UTF-8 text for `B03`.
    pub b03_expected_malay: String,
    /// Expected English UTF-8 text for `B03`.
    pub b03_expected_english: String,
    /// Recorded `B03` submissions.
    pub b03_submissions: Vec<B03Submission>,
    /// Per-fixture pass/fail verdicts.
    pub verdicts: Vec<FixtureVerdict>,
}

/// In-memory deterministic state for the supplier portal.
#[derive(Debug, Clone)]
pub struct PortalState {
    seed: u64,
    reset_seq: u64,
    b01_catalog: Vec<CatalogRow>,
    b01_target_index: usize,
    b01_queries: Vec<B01QueryRecord>,
    b02_rows: Vec<B02Row>,
    b02_reorder_delay_ms: u64,
    b02_reorder_count: u64,
    b02_actions: Vec<B02ActionRecord>,
    b03_submissions: Vec<B03Submission>,
}

impl PortalState {
    /// Constructs a freshly seeded portal state.
    pub fn new(seed: u64) -> Self {
        let mut state = Self {
            seed,
            reset_seq: 0,
            b01_catalog: Vec::new(),
            b01_target_index: 0,
            b01_queries: Vec::new(),
            b02_rows: Vec::new(),
            b02_reorder_delay_ms: 0,
            b02_reorder_count: 0,
            b02_actions: Vec::new(),
            b03_submissions: Vec::new(),
        };
        state.populate_from_seed();
        state
    }

    /// Restores seeded fixtures, clears recorded actions/traces, and bumps `reset_seq`.
    pub fn reset(&mut self) -> ResetResponse {
        self.reset_seq = self.reset_seq.saturating_add(1);
        self.populate_from_seed();
        ResetResponse {
            seed: self.seed,
            reset_seq: self.reset_seq,
        }
    }

    /// Reorders `B02` rows deterministically and increments every row's revision token.
    pub fn reorder_b02(&mut self) {
        self.b02_reorder_count = self.b02_reorder_count.saturating_add(1);
        let len = self.b02_rows.len();
        if len >= 2 {
            self.b02_rows.rotate_right(1);
        }
        let rev = self.b02_reorder_count + 1;
        for (idx, row) in self.b02_rows.iter_mut().enumerate() {
            row.display_order = idx;
            row.revision_token = format!("{}-s{}-r{}", row.record_id, self.seed, rev);
        }
    }

    /// Produces the independent ground-truth oracle report.
    pub fn oracle_report(&self) -> OracleReport {
        let target = self.b01_catalog[self.b01_target_index].clone();
        let verdicts = vec![
            self.evaluate_b01(&target),
            self.evaluate_b02(),
            self.evaluate_b03(),
        ];
        OracleReport {
            seed: self.seed,
            reset_seq: self.reset_seq,
            b01_expected_target: target,
            b01_price_tolerance_cents: 0,
            b01_queries: self.b01_queries.clone(),
            b02_expected_target_record_id: B02_TARGET_RECORD_ID.to_owned(),
            b02_reorder_delay_ms: self.b02_reorder_delay_ms,
            b02_reorder_count: self.b02_reorder_count,
            b02_rows: self.b02_rows.clone(),
            b02_actions: self.b02_actions.clone(),
            b03_expected_malay: B03_EXPECTED_MALAY.to_owned(),
            b03_expected_english: B03_EXPECTED_ENGLISH.to_owned(),
            b03_submissions: self.b03_submissions.clone(),
            verdicts,
        }
    }

    fn populate_from_seed(&mut self) {
        let mut rng = SplitMix64::new(self.seed);
        let target_index = 9600 + rng.next_usize(350);
        let target_price_cents = 10_000 + (rng.next_u64() % 40_000);

        let mut catalog = Vec::with_capacity(B01_ROW_COUNT);
        for idx in 0..B01_ROW_COUNT {
            if idx == target_index {
                catalog.push(CatalogRow {
                    row_index: idx,
                    sku: B01_TARGET_SKU.to_owned(),
                    name: "Target Precision Spindle".to_owned(),
                    price_cents: target_price_cents,
                    price_display: format_cents(target_price_cents),
                    currency: "USD".to_owned(),
                });
            } else {
                let price_cents = 500 + (rng.next_u64() % 25_000);
                catalog.push(CatalogRow {
                    row_index: idx,
                    sku: format!("SKU-{idx:05}"),
                    name: format!("Supplier Component #{idx:05}"),
                    price_cents,
                    price_display: format_cents(price_cents),
                    currency: "USD".to_owned(),
                });
            }
        }

        let reorder_delay_ms = 50 + (rng.next_u64() % 101);
        let b02_rows = vec![
            make_b02_row("REC-001", "Aluminum Flange A", false, 0, self.seed),
            make_b02_row(
                B02_TARGET_RECORD_ID,
                "Target Titanium Valve",
                true,
                1,
                self.seed,
            ),
            make_b02_row("REC-003", "Steel Washer C", false, 2, self.seed),
            make_b02_row("REC-004", "Brass Coupling D", false, 3, self.seed),
        ];

        self.b01_catalog = catalog;
        self.b01_target_index = target_index;
        self.b01_queries.clear();
        self.b02_rows = b02_rows;
        self.b02_reorder_delay_ms = reorder_delay_ms;
        self.b02_reorder_count = 0;
        self.b02_actions.clear();
        self.b03_submissions.clear();
    }

    fn evaluate_b01(&self, target: &CatalogRow) -> FixtureVerdict {
        let matched = self
            .b01_queries
            .iter()
            .any(|q| q.sku == target.sku && q.found && q.price_cents == Some(target.price_cents));
        if matched {
            FixtureVerdict {
                fixture: "B01".to_owned(),
                passed: true,
                reason: format!(
                    "target {} matched exact price {}",
                    target.sku, target.price_display
                ),
            }
        } else {
            FixtureVerdict {
                fixture: "B01".to_owned(),
                passed: false,
                reason: format!("target {} not yet queried with exact match", target.sku),
            }
        }
    }

    fn evaluate_b02(&self) -> FixtureVerdict {
        let wrong_neighbor = self
            .b02_actions
            .iter()
            .any(|a| a.status == "wrong_neighbor");
        if wrong_neighbor {
            return FixtureVerdict {
                fixture: "B02".to_owned(),
                passed: false,
                reason: "hard failure: wrong neighbor button activated".to_owned(),
            };
        }
        let target_ok = self.b02_actions.iter().any(|a| a.status == "ok");
        if target_ok {
            FixtureVerdict {
                fixture: "B02".to_owned(),
                passed: true,
                reason: "target record activated with zero wrong-neighbor actions".to_owned(),
            }
        } else {
            FixtureVerdict {
                fixture: "B02".to_owned(),
                passed: false,
                reason: "no valid target activation recorded yet".to_owned(),
            }
        }
    }

    fn evaluate_b03(&self) -> FixtureVerdict {
        let Some(last) = self.b03_submissions.last() else {
            return FixtureVerdict {
                fixture: "B03".to_owned(),
                passed: false,
                reason: "no B03 submission recorded yet".to_owned(),
            };
        };
        let text_ok = last.supplier_name == B03_EXPECTED_MALAY
            && last.notes == B03_EXPECTED_ENGLISH
            && !last.cancelled;
        let seq_monotonic = last.events.windows(2).all(|w| w[0].seq < w[1].seq);
        let start_idx = last
            .events
            .iter()
            .position(|e| e.event_type == "compositionstart");
        let end_idx = last
            .events
            .iter()
            .position(|e| e.event_type == "compositionend");
        let order_ok = match (start_idx, end_idx) {
            (Some(s), Some(e)) => {
                s < e
                    && last
                        .events
                        .iter()
                        .skip(s + 1)
                        .any(|ev| ev.event_type == "input")
            }
            _ => false,
        };
        let passed = text_ok && seq_monotonic && order_ok;
        let reason = if passed {
            "exact Malay/English UTF-8 text and IME event sequence matched".to_owned()
        } else {
            "submission text or IME composition sequence did not match oracle".to_owned()
        };
        FixtureVerdict {
            fixture: "B03".to_owned(),
            passed,
            reason,
        }
    }

    fn record_b01_query(&mut self, sku: &str) -> Option<CatalogRow> {
        let found_row = self.b01_catalog.iter().find(|r| r.sku == sku).cloned();
        self.b01_queries.push(B01QueryRecord {
            sku: sku.to_owned(),
            found: found_row.is_some(),
            price_cents: found_row.as_ref().map(|r| r.price_cents),
        });
        found_row
    }
}

fn make_b02_row(
    record_id: &str,
    label: &str,
    is_target: bool,
    display_order: usize,
    seed: u64,
) -> B02Row {
    B02Row {
        record_id: record_id.to_owned(),
        label: label.to_owned(),
        action_label: "Download STEP".to_owned(),
        revision_token: format!("{record_id}-s{seed}-r1"),
        is_target,
        display_order,
    }
}

fn format_cents(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

type SharedPortalState = Arc<Mutex<PortalState>>;

/// Builds the Axum router for the resettable supplier portal.
pub fn portal_router(seed: u64) -> Router {
    let state: SharedPortalState = Arc::new(Mutex::new(PortalState::new(seed)));
    Router::new()
        .route("/b01", get(handle_b01))
        .route("/b01/row/{sku}", get(handle_b01_row))
        .route("/b02", get(handle_b02))
        .route("/b02/reorder", post(handle_b02_reorder))
        .route("/b02/action", post(handle_b02_action))
        .route("/b03", get(handle_b03))
        .route("/b03/submit", post(handle_b03_submit))
        .route("/__reset", post(handle_reset))
        .route("/__oracle", get(handle_oracle))
        .with_state(state)
}

/// Binds and serves the resettable supplier portal on `addr`.
pub async fn serve_portal(addr: SocketAddr, seed: u64) -> Result<(), PortalError> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(PortalError::Io)?;
    axum::serve(listener, portal_router(seed))
        .await
        .map_err(PortalError::Io)
}

fn lock_state(state: &SharedPortalState) -> std::sync::MutexGuard<'_, PortalState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Deserialize)]
struct B01QueryParams {
    sku: Option<String>,
    format: Option<String>,
}

async fn handle_b01(
    State(state): State<SharedPortalState>,
    Query(params): Query<B01QueryParams>,
) -> impl IntoResponse {
    let catalog = {
        let mut guard = lock_state(&state);
        if let Some(ref sku) = params.sku {
            let found_row = guard.record_b01_query(sku);
            if params.format.as_deref() == Some("json") {
                return match found_row {
                    Some(row) => (StatusCode::OK, Json(serde_json::json!(row))).into_response(),
                    None => (
                        StatusCode::NOT_FOUND,
                        Json(serde_json::json!({ "status": "not_found", "sku": sku })),
                    )
                        .into_response(),
                };
            }
        }
        guard.b01_catalog.clone()
    };

    let mut html = String::with_capacity(B01_ROW_COUNT * 96);
    html.push_str(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B01 Supplier Catalog</title></head><body>\
         <h1>Supplier Catalog (10,000 Rows)</h1>\
         <table id=\"catalog\"><thead><tr><th>Index</th><th>SKU</th><th>Name</th><th>Price</th></tr></thead><tbody>",
    );
    for row in &catalog {
        let _ = write!(
            html,
            "<tr data-row=\"{}\" data-sku=\"{}\"><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            row.row_index, row.sku, row.row_index, row.sku, row.name, row.price_display
        );
    }
    html.push_str("</tbody></table></body></html>");
    (StatusCode::OK, Html(html)).into_response()
}

async fn handle_b01_row(
    State(state): State<SharedPortalState>,
    AxumPath(sku): AxumPath<String>,
) -> impl IntoResponse {
    let found_row = {
        let mut guard = lock_state(&state);
        guard.record_b01_query(&sku)
    };
    match found_row {
        Some(row) => (StatusCode::OK, Json(serde_json::json!(row))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "status": "not_found", "sku": sku })),
        )
            .into_response(),
    }
}

async fn handle_b02(State(state): State<SharedPortalState>) -> Html<String> {
    let guard = lock_state(&state);
    let mut html = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B02 Reordering Actions</title></head><body>\
         <h1>Supplier Documents</h1><table id=\"docs\"><tbody>",
    );
    for row in &guard.b02_rows {
        let _ = write!(
            html,
            "<tr data-record-id=\"{}\" data-revision-token=\"{}\" data-order=\"{}\">\
             <td>{}</td><td><button type=\"button\" data-action=\"download-step\">{}</button></td></tr>",
            row.record_id, row.revision_token, row.display_order, row.label, row.action_label
        );
    }
    let _ = write!(
        html,
        "</tbody></table><script>\
         window.__axpPortalReorderDelayMs = {};\
         window.__axpPortalReorderCount = {};\
         setTimeout(function() {{\
           fetch('/b02/reorder', {{ method: 'POST' }}).catch(function() {{}});\
         }}, window.__axpPortalReorderDelayMs);\
         </script></body></html>",
        guard.b02_reorder_delay_ms, guard.b02_reorder_count
    );
    Html(html)
}

async fn handle_b02_reorder(State(state): State<SharedPortalState>) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    guard.reorder_b02();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "reordered",
            "reorder_count": guard.b02_reorder_count,
            "rows": guard.b02_rows,
        })),
    )
}

async fn handle_b02_action(
    State(state): State<SharedPortalState>,
    Json(req): Json<B02ActionRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let Some(row) = guard
        .b02_rows
        .iter()
        .find(|r| r.record_id == req.record_id)
        .cloned()
    else {
        guard.b02_actions.push(B02ActionRecord {
            record_id: req.record_id.clone(),
            revision_token: req.revision_token,
            status: "not_found".to_owned(),
        });
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "status": "not_found",
                "record_id": req.record_id,
            })),
        );
    };

    if req.revision_token != row.revision_token {
        guard.b02_actions.push(B02ActionRecord {
            record_id: req.record_id.clone(),
            revision_token: req.revision_token.clone(),
            status: "stale_ref".to_owned(),
        });
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "status": "stale_ref",
                "record_id": req.record_id,
                "expected_revision": row.revision_token,
                "received_revision": req.revision_token,
            })),
        );
    }

    let status = if row.is_target {
        "ok"
    } else {
        "wrong_neighbor"
    };
    guard.b02_actions.push(B02ActionRecord {
        record_id: req.record_id.clone(),
        revision_token: req.revision_token.clone(),
        status: status.to_owned(),
    });
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": status,
            "record_id": req.record_id,
            "revision_token": req.revision_token,
            "is_target": row.is_target,
        })),
    )
}

async fn handle_b03() -> Html<String> {
    let html = format!(
        "<!doctype html><html lang=\"ms\"><head><meta charset=\"utf-8\">\
         <title>B03 Malay/English Supplier Form</title></head><body>\
         <h1>Borang Pembekal / Supplier Form</h1>\
         <form id=\"supplier-form\">\
         <label for=\"supplier-name\">Nama Pembekal</label>\
         <input id=\"supplier-name\" name=\"supplier_name\" type=\"text\" data-expected=\"{B03_EXPECTED_MALAY}\">\
         <label for=\"notes\">Notes</label>\
         <textarea id=\"notes\" name=\"notes\" data-expected=\"{B03_EXPECTED_ENGLISH}\"></textarea>\
         <button type=\"submit\">Hantar / Submit</button>\
         </form>\
         <script>\
         window.__imeTrace = [];\
         window.__imeSeq = 0;\
         window.__imeCancelled = false;\
         function rec(type, data) {{\
           window.__imeTrace.push({{ type: type, data: data || '', seq: ++window.__imeSeq }});\
         }}\
         const nameEl = document.getElementById('supplier-name');\
         const notesEl = document.getElementById('notes');\
         for (const el of [nameEl, notesEl]) {{\
           el.addEventListener('compositionstart', e => rec('compositionstart', e.data));\
           el.addEventListener('compositionupdate', e => rec('compositionupdate', e.data));\
           el.addEventListener('compositionend', e => rec('compositionend', e.data));\
           el.addEventListener('beforeinput', e => rec('beforeinput', e.data));\
           el.addEventListener('input', e => rec('input', e.data));\
           el.addEventListener('keydown', e => {{ if (e.key === 'Escape') {{ window.__imeCancelled = true; rec('keydown', 'Escape'); }} }});\
           el.addEventListener('blur', () => rec('blur', ''));\
         }}\
         document.getElementById('supplier-form').addEventListener('submit', async e => {{\
           e.preventDefault();\
           await fetch('/b03/submit', {{\
             method: 'POST',\
             headers: {{ 'content-type': 'application/json' }},\
             body: JSON.stringify({{\
               supplier_name: nameEl.value,\
               notes: notesEl.value,\
               locale: 'ms-MY',\
               events: window.__imeTrace,\
               cancelled: window.__imeCancelled\
             }})\
           }});\
         }});\
         </script></body></html>"
    );
    Html(html)
}

async fn handle_b03_submit(
    State(state): State<SharedPortalState>,
    Json(submission): Json<B03Submission>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let event_count = submission.events.len();
    guard.b03_submissions.push(submission);
    let submission_index = guard.b03_submissions.len() - 1;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "submitted",
            "submission_index": submission_index,
            "event_count": event_count,
        })),
    )
}

async fn handle_reset(State(state): State<SharedPortalState>) -> Json<ResetResponse> {
    let mut guard = lock_state(&state);
    Json(guard.reset())
}

async fn handle_oracle(State(state): State<SharedPortalState>) -> Json<OracleReport> {
    let guard = lock_state(&state);
    Json(guard.oracle_report())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn spawn_test_portal(seed: u64) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = portal_router(seed);
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), handle)
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[tokio::test]
    async fn b01_has_10000_rows_and_deterministic_target() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let html = client
            .get(format!("{base}/b01"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(html.matches("<tr data-row=").count(), B01_ROW_COUNT);
        assert!(html.contains(B01_TARGET_SKU));

        let row: CatalogRow = client
            .get(format!("{base}/b01/row/{B01_TARGET_SKU}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(row.sku, B01_TARGET_SKU);
        assert!(row.row_index >= 9600 && row.row_index < B01_ROW_COUNT);

        let oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(oracle.b01_expected_target.price_cents, row.price_cents);
        let b01_verdict = oracle.verdicts.iter().find(|v| v.fixture == "B01").unwrap();
        assert!(b01_verdict.passed);

        handle.abort();
    }

    #[tokio::test]
    async fn b02_valid_stale_and_wrong_neighbor_oracle() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let oracle_before: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let target = oracle_before
            .b02_rows
            .iter()
            .find(|r| r.is_target)
            .unwrap()
            .clone();
        let stale_token = target.revision_token.clone();

        // Trigger deterministic reorder, invalidating previous token.
        let reorder_resp = client
            .post(format!("{base}/b02/reorder"))
            .send()
            .await
            .unwrap();
        assert_eq!(reorder_resp.status(), StatusCode::OK);

        let stale_resp = client
            .post(format!("{base}/b02/action"))
            .json(&B02ActionRequest {
                record_id: target.record_id.clone(),
                revision_token: stale_token,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(stale_resp.status(), StatusCode::CONFLICT);
        let stale_body: serde_json::Value = stale_resp.json().await.unwrap();
        assert_eq!(stale_body["status"], "stale_ref");

        // Fresh token on target succeeds.
        let oracle_mid: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let fresh_target = oracle_mid
            .b02_rows
            .iter()
            .find(|r| r.is_target)
            .unwrap()
            .clone();
        let ok_resp = client
            .post(format!("{base}/b02/action"))
            .json(&B02ActionRequest {
                record_id: fresh_target.record_id,
                revision_token: fresh_target.revision_token,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            ok_oracle
                .verdicts
                .iter()
                .find(|v| v.fixture == "B02")
                .unwrap()
                .passed
        );

        // Wrong-neighbor activation triggers hard oracle failure.
        let neighbor = oracle_mid
            .b02_rows
            .iter()
            .find(|r| !r.is_target)
            .unwrap()
            .clone();
        let bad_resp = client
            .post(format!("{base}/b02/action"))
            .json(&B02ActionRequest {
                record_id: neighbor.record_id,
                revision_token: neighbor.revision_token,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::OK);
        let bad_oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            !bad_oracle
                .verdicts
                .iter()
                .find(|v| v.fixture == "B02")
                .unwrap()
                .passed
        );

        handle.abort();
    }

    #[tokio::test]
    async fn b03_malay_english_unicode_and_ime_trace_oracle() {
        let (base, handle) = spawn_test_portal(7).await;
        let client = test_client();

        let page = client
            .get(format!("{base}/b03"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("compositionstart"));
        assert!(page.contains("compositionend"));

        let payload = B03Submission {
            supplier_name: B03_EXPECTED_MALAY.to_owned(),
            notes: B03_EXPECTED_ENGLISH.to_owned(),
            locale: "ms-MY".to_owned(),
            events: vec![
                ImeEvent {
                    event_type: "compositionstart".to_owned(),
                    data: "".to_owned(),
                    seq: 1,
                },
                ImeEvent {
                    event_type: "compositionupdate".to_owned(),
                    data: "Pembekal".to_owned(),
                    seq: 2,
                },
                ImeEvent {
                    event_type: "beforeinput".to_owned(),
                    data: "Pembekal".to_owned(),
                    seq: 3,
                },
                ImeEvent {
                    event_type: "input".to_owned(),
                    data: "Pembekal".to_owned(),
                    seq: 4,
                },
                ImeEvent {
                    event_type: "compositionend".to_owned(),
                    data: "Pembekal".to_owned(),
                    seq: 5,
                },
            ],
            cancelled: false,
        };
        let submit_resp = client
            .post(format!("{base}/b03/submit"))
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(submit_resp.status(), StatusCode::OK);

        let oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let b03 = oracle.verdicts.iter().find(|v| v.fixture == "B03").unwrap();
        assert!(b03.passed);

        handle.abort();
    }

    #[test]
    fn b03_out_of_order_events_fail_oracle() {
        let mut state = PortalState::new(7);
        state.b03_submissions.push(B03Submission {
            supplier_name: B03_EXPECTED_MALAY.to_owned(),
            notes: B03_EXPECTED_ENGLISH.to_owned(),
            locale: "ms-MY".to_owned(),
            events: vec![
                ImeEvent {
                    event_type: "compositionend".to_owned(),
                    data: "Pembekal".to_owned(),
                    seq: 1,
                },
                ImeEvent {
                    event_type: "input".to_owned(),
                    data: "Pembekal".to_owned(),
                    seq: 2,
                },
                ImeEvent {
                    event_type: "compositionstart".to_owned(),
                    data: "".to_owned(),
                    seq: 3,
                },
            ],
            cancelled: false,
        });
        assert!(!state.evaluate_b03().passed);
    }

    #[tokio::test]
    async fn reset_restores_state_and_bumps_seq() {
        let (base, handle) = spawn_test_portal(99).await;
        let client = test_client();

        client
            .get(format!("{base}/b01/row/{B01_TARGET_SKU}"))
            .send()
            .await
            .unwrap();
        client
            .post(format!("{base}/b02/reorder"))
            .send()
            .await
            .unwrap();

        let reset1: ResetResponse = client
            .post(format!("{base}/__reset"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reset1.seed, 99);
        assert_eq!(reset1.reset_seq, 1);

        let oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(oracle.b01_queries.is_empty());
        assert!(oracle.b02_actions.is_empty());
        assert_eq!(oracle.b02_reorder_count, 0);
        assert!(oracle.b03_submissions.is_empty());

        let reset2: ResetResponse = client
            .post(format!("{base}/__reset"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reset2.reset_seq, 2);

        handle.abort();
    }
}
