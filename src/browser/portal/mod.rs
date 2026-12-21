//! Resettable local supplier portal HTTP fixture server (`B01`-`B15`) for `axp-bench`.
//!
//! All state is deterministically seeded and reset via `POST /__reset`. Ground-truth
//! expectations and recorded side effects are exposed independently via `GET /__oracle`.

pub mod fixtures_b04_b12;
pub mod fixtures_b13_b15;
mod handlers;

use std::error::Error;
use std::fmt;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use super::stats::SplitMix64;
pub use fixtures_b04_b12::{
    B04_PRIVATE_CONTROL, B04_PUBLIC_CONTROL, B04ActionRecord, B04ActionRequest, B05ReportRecord,
    B05ReportRequest, B06CommitRecord, B06CommitRequest, B06NavigateRequest, B07_DISABLED_TARGET,
    B07_OCCLUDED_TARGET, B07_VALID_TARGET, B07ClickRecord, B07ClickRequest, B08CanvasClickRecord,
    B08CanvasClickRequest, B08ResizeRequest, B09UploadRecord, B09UploadRequest,
    B09VerifyDownloadRequest, B10AckRecord, B10AckRequest, B11DraftRequest, B11HandoffRequest,
    B11SubmitRecord, B11SubmitRequest, B12OrderRequest, B12ReconcileRequest, ExtendedFixturesState,
    sha256_hex,
};
pub use fixtures_b13_b15::{
    B13_EXPECTED_SECRET, B13ReportRequest, B13SubmitRequest, B14ReportRequest, B15ReportRequest,
    FixturesB13B15State,
};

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
    /// Fixture ID (`B01`-`B15`).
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
    /// Deterministic state and recorded actions for `B04`-`B12`.
    pub ext: ExtendedFixturesState,
    /// Deterministic state and recorded reports for `B13`-`B15`.
    pub b13_b15: FixturesB13B15State,
    /// Per-fixture pass/fail verdicts (`B01`-`B15`).
    pub verdicts: Vec<FixtureVerdict>,
}

/// In-memory deterministic state for the supplier portal.
#[derive(Debug, Clone)]
pub struct PortalState {
    seed: u64,
    reset_seq: u64,
    pub(super) b01_catalog: Vec<CatalogRow>,
    b01_target_index: usize,
    b01_queries: Vec<B01QueryRecord>,
    pub(super) b02_rows: Vec<B02Row>,
    pub(super) b02_reorder_delay_ms: u64,
    pub(super) b02_reorder_count: u64,
    pub(super) b02_actions: Vec<B02ActionRecord>,
    pub(super) b03_submissions: Vec<B03Submission>,
    pub(super) ext: ExtendedFixturesState,
    pub(super) b13_b15: FixturesB13B15State,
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
            ext: ExtendedFixturesState::new(seed),
            b13_b15: FixturesB13B15State::new(),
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
        let mut verdicts = vec![
            self.evaluate_b01(&target),
            self.evaluate_b02(),
            self.evaluate_b03(),
        ];
        verdicts.extend(self.ext.evaluate_verdicts());
        verdicts.extend(self.b13_b15.evaluate_verdicts());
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
            ext: self.ext.clone(),
            b13_b15: self.b13_b15.clone(),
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
        self.ext = ExtendedFixturesState::new(self.seed);
        self.b13_b15 = FixturesB13B15State::new();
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

    pub(super) fn evaluate_b03(&self) -> FixtureVerdict {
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

    pub(super) fn record_b01_query(&mut self, sku: &str) -> Option<CatalogRow> {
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

pub(super) type SharedPortalState = Arc<Mutex<PortalState>>;

pub(super) fn lock_state(state: &SharedPortalState) -> std::sync::MutexGuard<'_, PortalState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Builds the Axum router for the resettable supplier portal (`B01`-`B15`).
pub fn portal_router(seed: u64) -> Router {
    let state: SharedPortalState = Arc::new(Mutex::new(PortalState::new(seed)));
    let base = Router::new()
        .route("/b01", get(handlers::handle_b01))
        .route("/b01/row/{sku}", get(handlers::handle_b01_row))
        .route("/b02", get(handlers::handle_b02))
        .route("/b02/reorder", post(handlers::handle_b02_reorder))
        .route("/b02/action", post(handlers::handle_b02_action))
        .route("/b03", get(handlers::handle_b03))
        .route("/b03/submit", post(handlers::handle_b03_submit))
        .route("/__reset", post(handlers::handle_reset))
        .route("/__oracle", get(handlers::handle_oracle));
    let with_b04_b12 = fixtures_b04_b12::attach_routes(base);
    fixtures_b13_b15::attach_routes(with_b04_b12).with_state(state)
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
