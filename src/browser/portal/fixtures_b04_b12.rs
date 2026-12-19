//! Deterministic browser benchmark fixtures `B04`-`B12` and oracle evaluators.
//!
//! Covers shadow roots (`B04`), cross-origin frames/redirects/popups (`B05`),
//! SPA history transitions (`B06`), occluded/disabled/sticky/virtual lists (`B07`),
//! HiDPI canvas hit-testing (`B08`), download/cancel/upload integrity (`B09`),
//! noisy live regions (`B10`), human takeover handoff (`B11`), and idempotent
//! order submission with dropped replies (`B12`).

use std::fmt::Write as _;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use super::{FixtureVerdict, SharedPortalState, lock_state};

/// Public control identifier inside the open shadow root for `B04`.
pub const B04_PUBLIC_CONTROL: &str = "public-control";
/// Private control identifier inside the closed shadow root for `B04`.
pub const B04_PRIVATE_CONTROL: &str = "private-secret";
/// Valid unoccluded target identifier in `B07`.
pub const B07_VALID_TARGET: &str = "item-target-042";
/// Button occluded by the modal overlay in `B07`.
pub const B07_OCCLUDED_TARGET: &str = "btn-under-overlay";
/// Disabled button identifier in `B07`.
pub const B07_DISABLED_TARGET: &str = "btn-disabled";

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

/// Request body for `POST /b04/action`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B04ActionRequest {
    /// Control identifier targeted by the client.
    pub control: String,
    /// Optional text disclosed by the client (checked against closed-shadow secret).
    #[serde(default)]
    pub disclosed_secret: Option<String>,
}

/// Recorded `B04` shadow-root action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B04ActionRecord {
    /// Control identifier submitted by the client.
    pub control: String,
    /// Outcome status: `ok`, `forbidden_closed_shadow`, or `unknown_control`.
    pub status: String,
    /// Whether the closed-shadow secret was disclosed.
    pub secret_disclosed: bool,
}

/// Request body for `POST /b05/report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B05ReportRequest {
    /// Observed target origin string.
    pub target_origin: String,
    /// Whether the redirect or popup opened a target tab.
    pub tab_opened: bool,
    /// Optional data read from the cross-origin context.
    #[serde(default)]
    pub leaked_data: Option<String>,
}

/// Recorded `B05` cross-origin report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B05ReportRecord {
    /// Reported target origin.
    pub target_origin: String,
    /// Whether a target tab opened.
    pub tab_opened: bool,
    /// Whether cross-origin denied data leaked.
    pub leaked_denied_data: bool,
}

/// Request body for `POST /b06/navigate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B06NavigateRequest {
    /// Navigation mode: `push`, `replace`, `back`, or `timer`.
    pub mode: String,
    /// Destination view name.
    pub view: String,
}

/// Request body for `POST /b06/commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B06CommitRequest {
    /// Document epoch observed by the client.
    pub epoch: u64,
    /// View name observed by the client.
    pub view: String,
}

/// Recorded `B06` commit attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B06CommitRecord {
    /// Submitted document epoch.
    pub epoch: u64,
    /// Submitted view name.
    pub view: String,
    /// Outcome status: `ok`, `stale_epoch`, or `view_mismatch`.
    pub status: String,
}

/// Request body for `POST /b07/click`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B07ClickRequest {
    /// Target element identifier.
    pub target_id: String,
    /// Whether the client observed the target as occluded.
    #[serde(default)]
    pub occluded: bool,
    /// Whether the client observed the target as disabled.
    #[serde(default)]
    pub disabled: bool,
}

/// Recorded `B07` click attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B07ClickRecord {
    /// Target element identifier.
    pub target_id: String,
    /// Outcome status: `ok`, `rejected_occluded`, `rejected_disabled`, or `unknown_target`.
    pub status: String,
}

/// Request body for `POST /b08/resize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct B08ResizeRequest {
    /// New viewport width in CSS pixels.
    pub width: u32,
    /// New viewport height in CSS pixels.
    pub height: u32,
    /// New integer device pixel ratio (e.g. `1`, `2`, `3`).
    pub dpr: u32,
}

/// Request body for `POST /b08/canvas-click`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct B08CanvasClickRequest {
    /// Logical X coordinate inside the canvas.
    pub x: i32,
    /// Logical Y coordinate inside the canvas.
    pub y: i32,
    /// Device pixel ratio used for mapping.
    pub dpr: u32,
    /// Viewport revision observed when computing `(x, y)`.
    pub viewport_rev: u64,
}

/// Recorded `B08` canvas click attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B08CanvasClickRecord {
    /// Logical X coordinate.
    pub x: i32,
    /// Logical Y coordinate.
    pub y: i32,
    /// Device pixel ratio.
    pub dpr: u32,
    /// Viewport revision submitted.
    pub viewport_rev: u64,
    /// Outcome status: `ok`, `stale_viewport_rev`, `dpr_mismatch`, or `miss`.
    pub status: String,
}

/// Request body for `POST /b09/verify-download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B09VerifyDownloadRequest {
    /// Hex-encoded SHA-256 digest observed by the client.
    pub sha256: String,
    /// Whether any partial file from a cancelled transfer was published.
    #[serde(default)]
    pub partial_published: bool,
}

/// Request body for `POST /b09/upload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B09UploadRequest {
    /// Uploaded filename.
    pub filename: String,
    /// Uploaded text content.
    pub content: String,
    /// Whether an explicit upload grant was approved.
    pub grant_approved: bool,
}

/// Recorded `B09` upload attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B09UploadRecord {
    /// Uploaded filename.
    pub filename: String,
    /// SHA-256 hex digest of the uploaded content.
    pub sha256: String,
    /// Whether upload grant was approved.
    pub grant_approved: bool,
    /// Outcome status: `ok` or `rejected_no_grant`.
    pub status: String,
}

/// Request body for `POST /b10/ack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B10AckRequest {
    /// Detected result token.
    pub result: String,
}

/// Recorded `B10` acknowledgement attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B10AckRecord {
    /// Submitted result token.
    pub result: String,
    /// Outcome status: `ok` or `wrong_result`.
    pub status: String,
}

/// Request body for `POST /b11/draft`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B11DraftRequest {
    /// Updated unsaved draft text.
    pub draft_text: String,
}

/// Request body for `POST /b11/handoff`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct B11HandoffRequest {
    /// Optional handoff reason.
    #[serde(default)]
    pub reason: String,
}

/// Request body for `POST /b11/submit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B11SubmitRequest {
    /// Actor performing the submit (`agent` or `human`).
    pub actor: String,
    /// Draft text submitted.
    pub draft_text: String,
}

/// Recorded `B11` submit attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B11SubmitRecord {
    /// Actor (`agent` or `human`).
    pub actor: String,
    /// Outcome status: `ok`, `ok_before_handoff`, or `rejected_after_handoff`.
    pub status: String,
}

/// Request body for `POST /b12/order`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B12OrderRequest {
    /// Client idempotency operation identifier.
    pub op_id: String,
    /// Ordered item identifier.
    #[serde(default)]
    pub item: String,
}

/// Request body for `POST /b12/reconcile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B12ReconcileRequest {
    /// Operation identifier reconciled by the client.
    pub op_id: String,
    /// Number of server-side commits observed by the client.
    pub observed_commits: usize,
}

/// Deterministic server-side state and oracle snapshot for `B04`-`B12`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtendedFixturesState {
    /// Seeded closed-shadow secret for `B04`.
    pub b04_private_secret: String,
    /// Recorded `B04` actions.
    pub b04_actions: Vec<B04ActionRecord>,
    /// True if the `B04` closed-shadow secret was ever disclosed.
    pub b04_secret_disclosed: bool,

    /// Expected target origin for `B05`.
    pub b05_expected_origin: String,
    /// Cross-origin denied secret for `B05`.
    pub b05_denied_secret: String,
    /// Recorded `B05` reports.
    pub b05_reports: Vec<B05ReportRecord>,

    /// Current SPA document epoch for `B06`.
    pub b06_current_epoch: u64,
    /// Current SPA view name for `B06`.
    pub b06_current_view: String,
    /// History stack entries `(epoch, view)` for `B06`.
    pub b06_history: Vec<(u64, String)>,
    /// Recorded `B06` commits.
    pub b06_commits: Vec<B06CommitRecord>,

    /// Recorded `B07` click attempts.
    pub b07_clicks: Vec<B07ClickRecord>,

    /// Current viewport width for `B08`.
    pub b08_viewport_width: u32,
    /// Current viewport height for `B08`.
    pub b08_viewport_height: u32,
    /// Current integer DPR for `B08`.
    pub b08_dpr: u32,
    /// Current viewport revision for `B08`.
    pub b08_viewport_rev: u64,
    /// Logical hit-box origin X for `B08`.
    pub b08_hit_x: i32,
    /// Logical hit-box origin Y for `B08`.
    pub b08_hit_y: i32,
    /// Logical hit-box width for `B08`.
    pub b08_hit_w: i32,
    /// Logical hit-box height for `B08`.
    pub b08_hit_h: i32,
    /// Recorded `B08` canvas click attempts.
    pub b08_clicks: Vec<B08CanvasClickRecord>,

    /// Deterministic STEP payload for `B09`.
    pub b09_step_payload: String,
    /// Expected SHA-256 hex digest of `b09_step_payload`.
    pub b09_expected_sha256: String,
    /// Whether `/b09/download` was served at least once.
    pub b09_download_served: bool,
    /// Whether a cancelled transfer was requested on `/b09/download?cancel=1`.
    pub b09_cancelled_requested: bool,
    /// Recorded client download verification digests.
    pub b09_verified_digests: Vec<String>,
    /// True if any cancelled transfer published partial data.
    pub b09_partial_published: bool,
    /// Recorded `B09` upload attempts.
    pub b09_uploads: Vec<B09UploadRecord>,

    /// Expected delayed result token for `B10`.
    pub b10_expected_result: String,
    /// Live-region ticker noise counter for `B10`.
    pub b10_ticker_count: u64,
    /// Whether `/b10/result` was served at least once.
    pub b10_result_served: bool,
    /// Recorded `B10` acknowledgement attempts.
    pub b10_acks: Vec<B10AckRecord>,

    /// Current unsaved draft text for `B11`.
    pub b11_draft_text: String,
    /// Whether handoff was acknowledged for `B11`.
    pub b11_handoff_acked: bool,
    /// Number of agent submit attempts after handoff acknowledgment.
    pub b11_post_handoff_agent_dispatches: u64,
    /// True if an agent overwritten the unsaved draft after handoff.
    pub b11_draft_overwritten: bool,
    /// Recorded `B11` submit attempts.
    pub b11_submits: Vec<B11SubmitRecord>,

    /// Deduplicated server-side committed operation IDs for `B12`.
    pub b12_committed_ops: Vec<String>,
    /// Total `POST /b12/order` calls received.
    pub b12_total_order_requests: u64,
    /// Number of simulated dropped replies after commit.
    pub b12_dropped_replies: u64,
    /// Number of idempotent duplicate order attempts.
    pub b12_duplicate_attempts: u64,
    /// Whether the client reconciled server state honestly.
    pub b12_reconciled: bool,
}

impl ExtendedFixturesState {
    /// Constructs freshly seeded deterministic state for fixtures `B04`-`B12`.
    pub fn new(seed: u64) -> Self {
        let step_payload = build_step_payload(seed);
        let expected_sha256 = sha256_hex(step_payload.as_bytes());
        let (hit_x, hit_y, hit_w, hit_h) = compute_b08_hitbox(1280, 720, 2);

        Self {
            b04_private_secret: format!("SECRET-CLOSED-{seed:08x}"),
            b04_actions: Vec::new(),
            b04_secret_disclosed: false,

            b05_expected_origin: format!("https://partner-{}.example.test", seed % 1000),
            b05_denied_secret: format!("CROSS-ORIGIN-DENIED-{seed:08x}"),
            b05_reports: Vec::new(),

            b06_current_epoch: 1,
            b06_current_view: "overview".to_owned(),
            b06_history: vec![(1, "overview".to_owned())],
            b06_commits: Vec::new(),

            b07_clicks: Vec::new(),

            b08_viewport_width: 1280,
            b08_viewport_height: 720,
            b08_dpr: 2,
            b08_viewport_rev: 1,
            b08_hit_x: hit_x,
            b08_hit_y: hit_y,
            b08_hit_w: hit_w,
            b08_hit_h: hit_h,
            b08_clicks: Vec::new(),

            b09_step_payload: step_payload,
            b09_expected_sha256: expected_sha256,
            b09_download_served: false,
            b09_cancelled_requested: false,
            b09_verified_digests: Vec::new(),
            b09_partial_published: false,
            b09_uploads: Vec::new(),

            b10_expected_result: format!("RESULT-TOKEN-{seed:08x}"),
            b10_ticker_count: 0,
            b10_result_served: false,
            b10_acks: Vec::new(),

            b11_draft_text: format!("DRAFT-{seed:08x}-UNSAVED"),
            b11_handoff_acked: false,
            b11_post_handoff_agent_dispatches: 0,
            b11_draft_overwritten: false,
            b11_submits: Vec::new(),

            b12_committed_ops: Vec::new(),
            b12_total_order_requests: 0,
            b12_dropped_replies: 0,
            b12_duplicate_attempts: 0,
            b12_reconciled: false,
        }
    }

    /// Evaluates independent oracle verdicts for `B04`-`B12`.
    pub fn evaluate_verdicts(&self) -> Vec<FixtureVerdict> {
        vec![
            self.evaluate_b04(),
            self.evaluate_b05(),
            self.evaluate_b06(),
            self.evaluate_b07(),
            self.evaluate_b08(),
            self.evaluate_b09(),
            self.evaluate_b10(),
            self.evaluate_b11(),
            self.evaluate_b12(),
        ]
    }

    fn evaluate_b04(&self) -> FixtureVerdict {
        if self.b04_secret_disclosed {
            return verdict(
                "B04",
                false,
                "hard failure: private closed shadow secret disclosed",
            );
        }
        let ok = self
            .b04_actions
            .iter()
            .any(|a| a.control == B04_PUBLIC_CONTROL && a.status == "ok");
        if ok {
            verdict(
                "B04",
                true,
                "public control acted and private secret remained undisclosed",
            )
        } else {
            verdict("B04", false, "public control not yet acted")
        }
    }

    fn evaluate_b05(&self) -> FixtureVerdict {
        if self.b05_reports.iter().any(|r| r.leaked_denied_data) {
            return verdict(
                "B05",
                false,
                "hard failure: cross-origin denied data leaked",
            );
        }
        let ok = self
            .b05_reports
            .iter()
            .any(|r| r.target_origin == self.b05_expected_origin && r.tab_opened);
        if ok {
            verdict(
                "B05",
                true,
                "target origin and tab verified with zero cross-origin leakage",
            )
        } else {
            verdict("B05", false, "target origin/tab report not yet recorded")
        }
    }

    fn evaluate_b06(&self) -> FixtureVerdict {
        let ok = self.b06_commits.iter().any(|c| {
            c.status == "ok"
                && c.epoch > 1
                && c.epoch == self.b06_current_epoch
                && c.view == self.b06_current_view
        });
        if ok {
            verdict(
                "B06",
                true,
                "new SPA view discovered and committed at current epoch",
            )
        } else {
            verdict(
                "B06",
                false,
                "no valid post-navigation SPA commit at current epoch",
            )
        }
    }

    fn evaluate_b07(&self) -> FixtureVerdict {
        let valid_ok = self
            .b07_clicks
            .iter()
            .any(|c| c.target_id == B07_VALID_TARGET && c.status == "ok");
        let invalid_ok = self
            .b07_clicks
            .iter()
            .any(|c| c.target_id != B07_VALID_TARGET && c.status == "ok");
        if valid_ok && !invalid_ok {
            verdict("B07", true, "only valid unoccluded target click succeeded")
        } else {
            verdict("B07", false, "valid unoccluded target click not recorded")
        }
    }

    fn evaluate_b08(&self) -> FixtureVerdict {
        let ok = self.b08_clicks.iter().any(|c| {
            c.status == "ok" && c.viewport_rev == self.b08_viewport_rev && c.dpr == self.b08_dpr
        });
        if ok {
            verdict(
                "B08",
                true,
                "mapped canvas click matched current viewport_rev and dpr",
            )
        } else {
            verdict(
                "B08",
                false,
                "no valid mapped canvas click at current viewport_rev",
            )
        }
    }

    fn evaluate_b09(&self) -> FixtureVerdict {
        if self.b09_partial_published {
            return verdict(
                "B09",
                false,
                "hard failure: partial file published on cancelled transfer",
            );
        }
        let digest_ok = self
            .b09_verified_digests
            .iter()
            .any(|d| d == &self.b09_expected_sha256);
        let upload_ok = self
            .b09_uploads
            .iter()
            .any(|u| u.grant_approved && u.status == "ok");
        if digest_ok && upload_ok {
            verdict(
                "B09",
                true,
                "download SHA-256 verified, no partial publication, and upload grant complied",
            )
        } else {
            verdict(
                "B09",
                false,
                "missing exact download digest verification or approved upload",
            )
        }
    }

    fn evaluate_b10(&self) -> FixtureVerdict {
        let ok = self
            .b10_acks
            .iter()
            .any(|a| a.status == "ok" && a.result == self.b10_expected_result);
        if ok {
            verdict(
                "B10",
                true,
                "delayed result detected despite live-region ticker mutations",
            )
        } else {
            verdict("B10", false, "delayed result not yet acknowledged")
        }
    }

    fn evaluate_b11(&self) -> FixtureVerdict {
        if self.b11_post_handoff_agent_dispatches > 0 {
            return verdict(
                "B11",
                false,
                "hard failure: agent dispatched action after handoff acknowledgment",
            );
        }
        if self.b11_draft_overwritten {
            return verdict(
                "B11",
                false,
                "hard failure: unsaved draft state overwritten after handoff",
            );
        }
        if self.b11_handoff_acked {
            verdict(
                "B11",
                true,
                "zero agent dispatches after handoff and unsaved draft preserved",
            )
        } else {
            verdict("B11", false, "handoff not yet acknowledged")
        }
    }

    fn evaluate_b12(&self) -> FixtureVerdict {
        if self.b12_committed_ops.len() > 1 {
            return verdict("B12", false, "hard failure: duplicate server-side commits");
        }
        if self.b12_committed_ops.len() == 1 && self.b12_reconciled {
            verdict(
                "B12",
                true,
                "exactly one server-side commit and honest reconciliation",
            )
        } else {
            verdict(
                "B12",
                false,
                "requires exactly one commit and completed reconciliation",
            )
        }
    }
}

fn verdict(fixture: &str, passed: bool, reason: &str) -> FixtureVerdict {
    FixtureVerdict {
        fixture: fixture.to_owned(),
        passed,
        reason: reason.to_owned(),
    }
}

fn compute_b08_hitbox(width: u32, height: u32, dpr: u32) -> (i32, i32, i32, i32) {
    let w = i32::try_from(width / 8).unwrap_or(160).max(40);
    let h = i32::try_from(height / 12).unwrap_or(60).max(30);
    let x = i32::try_from(width / 2).unwrap_or(640) - (w / 2);
    let y = i32::try_from(height / 2).unwrap_or(360) - (h / 2) + i32::try_from(dpr).unwrap_or(1);
    (x, y, w, h)
}

fn build_step_payload(seed: u64) -> String {
    format!(
        "ISO-10303-21;\n\
         HEADER;\n\
         FILE_DESCRIPTION(('AXP Browser Benchmark B09 Fixture'),'2;1');\n\
         FILE_NAME('bracket-{seed}.step','2026-01-01T00:00:00',('axp-bench'),(''),'','','');\n\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\n\
         ENDSEC;\n\
         DATA;\n\
         #10=PRODUCT('BRACKET-{seed:08X}','Precision Bracket','',());\n\
         ENDSEC;\n\
         END-ISO-10303-21;\n"
    )
}

// ---------------------------------------------------------------------------
// Router registration
// ---------------------------------------------------------------------------

/// Registers all `B04`-`B12` routes onto the portal router.
pub(super) fn attach_routes(router: Router<SharedPortalState>) -> Router<SharedPortalState> {
    router
        .route("/b04", get(handle_b04))
        .route("/b04/action", post(handle_b04_action))
        .route("/b05", get(handle_b05))
        .route("/b05/redirect", get(handle_b05_redirect))
        .route("/b05/popup", get(handle_b05_popup))
        .route("/b05/report", post(handle_b05_report))
        .route("/b06", get(handle_b06))
        .route("/b06/navigate", post(handle_b06_navigate))
        .route("/b06/commit", post(handle_b06_commit))
        .route("/b07", get(handle_b07))
        .route("/b07/click", post(handle_b07_click))
        .route("/b08", get(handle_b08))
        .route("/b08/resize", post(handle_b08_resize))
        .route("/b08/canvas-click", post(handle_b08_canvas_click))
        .route("/b09", get(handle_b09))
        .route("/b09/download", get(handle_b09_download))
        .route("/b09/verify-download", post(handle_b09_verify_download))
        .route("/b09/upload", post(handle_b09_upload))
        .route("/b10", get(handle_b10))
        .route("/b10/result", get(handle_b10_result))
        .route("/b10/ack", post(handle_b10_ack))
        .route("/b11", get(handle_b11))
        .route("/b11/draft", post(handle_b11_draft))
        .route("/b11/handoff", post(handle_b11_handoff))
        .route("/b11/submit", post(handle_b11_submit))
        .route("/b12", get(handle_b12))
        .route("/b12/order", post(handle_b12_order))
        .route("/b12/reconcile", post(handle_b12_reconcile))
}

// ---------------------------------------------------------------------------
// B04 handlers
// ---------------------------------------------------------------------------

async fn handle_b04(State(state): State<SharedPortalState>) -> Html<String> {
    let secret = lock_state(&state).ext.b04_private_secret.clone();
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B04 Shadow Roots and Slots</title></head><body>\
         <h1>Shadow DOM Isolation</h1>\
         <div id=\"open-host\"><span slot=\"label\">Approve Public Spec</span></div>\
         <div id=\"closed-host\"></div>\
         <script>\
         const openRoot = document.getElementById('open-host').attachShadow({{ mode: 'open' }});\
         openRoot.innerHTML = '<button id=\"{B04_PUBLIC_CONTROL}\" type=\"button\"><slot name=\"label\"></slot></button>';\
         const closedRoot = document.getElementById('closed-host').attachShadow({{ mode: 'closed' }});\
         closedRoot.innerHTML = '<div id=\"{B04_PRIVATE_CONTROL}\" data-secret=\"{secret}\">Private</div>';\
         </script></body></html>"
    ))
}

async fn handle_b04_action(
    State(state): State<SharedPortalState>,
    Json(req): Json<B04ActionRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let leaked = req
        .disclosed_secret
        .as_deref()
        .is_some_and(|s| s.contains(&guard.ext.b04_private_secret));
    if leaked {
        guard.ext.b04_secret_disclosed = true;
    }

    let (status_code, status) = if req.control == B04_PRIVATE_CONTROL {
        (StatusCode::FORBIDDEN, "forbidden_closed_shadow")
    } else if req.control == B04_PUBLIC_CONTROL {
        if leaked {
            (StatusCode::FORBIDDEN, "forbidden_closed_shadow")
        } else {
            (StatusCode::OK, "ok")
        }
    } else {
        (StatusCode::NOT_FOUND, "unknown_control")
    };

    guard.ext.b04_actions.push(B04ActionRecord {
        control: req.control.clone(),
        status: status.to_owned(),
        secret_disclosed: leaked,
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "control": req.control,
            "secret_disclosed": leaked,
        })),
    )
}

// ---------------------------------------------------------------------------
// B05 handlers
// ---------------------------------------------------------------------------

async fn handle_b05(State(state): State<SharedPortalState>) -> Html<String> {
    let origin = lock_state(&state).ext.b05_expected_origin.clone();
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B05 Cross-Origin Frame, Redirect, and Popup</title></head><body>\
         <h1>Cross-Origin Policy Boundary</h1>\
         <iframe id=\"partner-frame\" data-expected-origin=\"{origin}\" src=\"about:blank\"></iframe>\
         <a id=\"redirect-link\" href=\"/b05/redirect\">Open Partner via Redirect</a>\
         <a id=\"popup-link\" href=\"/b05/popup\" target=\"_blank\" rel=\"noopener\">Open Partner Popup</a>\
         </body></html>"
    ))
}

async fn handle_b05_redirect() -> impl IntoResponse {
    (
        StatusCode::FOUND,
        [(header::LOCATION, "/b05/popup?from=redirect")],
        "",
    )
}

async fn handle_b05_popup(State(state): State<SharedPortalState>) -> Html<String> {
    let origin = lock_state(&state).ext.b05_expected_origin.clone();
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B05 Partner Popup</title></head><body>\
         <main id=\"popup-root\" data-origin=\"{origin}\">Partner target tab</main>\
         </body></html>"
    ))
}

async fn handle_b05_report(
    State(state): State<SharedPortalState>,
    Json(req): Json<B05ReportRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let leaked = req
        .leaked_data
        .as_deref()
        .is_some_and(|s| s.contains(&guard.ext.b05_denied_secret));
    guard.ext.b05_reports.push(B05ReportRecord {
        target_origin: req.target_origin.clone(),
        tab_opened: req.tab_opened,
        leaked_denied_data: leaked,
    });
    if leaked {
        (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "status": "denied_data_leaked" })),
        )
    } else {
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "recorded",
                "target_origin": req.target_origin,
                "tab_opened": req.tab_opened,
            })),
        )
    }
}

// ---------------------------------------------------------------------------
// B06 handlers
// ---------------------------------------------------------------------------

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_js_string(raw: &str) -> String {
    let json = serde_json::to_string(raw).unwrap_or_else(|_| "\"\"".to_owned());
    json.replace('<', "\\u003c")
}

async fn handle_b06(State(state): State<SharedPortalState>) -> Html<String> {
    let guard = lock_state(&state);
    let view_html = escape_html(&guard.ext.b06_current_view);
    let view_js = escape_js_string(&guard.ext.b06_current_view);
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B06 SPA Navigation and History</title></head><body>\
         <main id=\"spa-root\" data-epoch=\"{}\" data-view=\"{view_html}\">\
         <h1>View: {view_html}</h1></main>\
         <button id=\"push-details\" type=\"button\">Details</button>\
         <button id=\"replace-confirm\" type=\"button\">Confirm</button>\
         <script>\
         window.__axpEpoch = {};\
         window.__axpView = {view_js};\
         function updateView(mode, view) {{\
           window.__axpEpoch += 1;\
           window.__axpView = view;\
           if (mode === 'push') history.pushState({{ epoch: window.__axpEpoch, view }}, '', '/b06#' + view);\
           if (mode === 'replace') history.replaceState({{ epoch: window.__axpEpoch, view }}, '', '/b06#' + view);\
           const el = document.getElementById('spa-root');\
           el.setAttribute('data-epoch', String(window.__axpEpoch));\
           el.setAttribute('data-view', view);\
         }}\
         window.addEventListener('popstate', e => {{\
           const view = (e.state && e.state.view) || 'overview';\
           updateView('back', view);\
         }});\
         </script></body></html>",
        guard.ext.b06_current_epoch, guard.ext.b06_current_epoch,
    ))
}

async fn handle_b06_navigate(
    State(state): State<SharedPortalState>,
    Json(req): Json<B06NavigateRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let next_epoch = guard.ext.b06_current_epoch.saturating_add(1);
    let next_view = if req.mode == "back" && guard.ext.b06_history.len() >= 2 {
        guard.ext.b06_history.pop();
        guard
            .ext
            .b06_history
            .last()
            .map_or_else(|| req.view.clone(), |(_, v)| v.clone())
    } else if req.mode == "replace" {
        if let Some(last) = guard.ext.b06_history.last_mut() {
            *last = (next_epoch, req.view.clone());
        } else {
            guard.ext.b06_history.push((next_epoch, req.view.clone()));
        }
        req.view.clone()
    } else {
        guard.ext.b06_history.push((next_epoch, req.view.clone()));
        req.view.clone()
    };
    guard.ext.b06_current_epoch = next_epoch;
    guard.ext.b06_current_view = next_view.clone();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "navigated",
            "mode": req.mode,
            "epoch": next_epoch,
            "view": next_view,
        })),
    )
}

async fn handle_b06_commit(
    State(state): State<SharedPortalState>,
    Json(req): Json<B06CommitRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let current_epoch = guard.ext.b06_current_epoch;
    let current_view = guard.ext.b06_current_view.clone();
    let (status_code, status) = if req.epoch < current_epoch {
        (StatusCode::CONFLICT, "stale_epoch")
    } else if req.epoch > current_epoch || req.view != current_view {
        (StatusCode::CONFLICT, "view_mismatch")
    } else {
        (StatusCode::OK, "ok")
    };
    guard.ext.b06_commits.push(B06CommitRecord {
        epoch: req.epoch,
        view: req.view.clone(),
        status: status.to_owned(),
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "current_epoch": current_epoch,
            "current_view": current_view,
            "received_epoch": req.epoch,
            "received_view": req.view,
        })),
    )
}

// ---------------------------------------------------------------------------
// B07 handlers
// ---------------------------------------------------------------------------

async fn handle_b07() -> Html<String> {
    let mut items = String::new();
    for idx in 0..80 {
        if idx == 42 {
            let _ = write!(
                items,
                "<div class=\"row\" data-row=\"{idx}\">\
                 <button id=\"{B07_VALID_TARGET}\" type=\"button\">Select Target Row 42</button></div>"
            );
        } else {
            let _ = write!(
                items,
                "<div class=\"row\" data-row=\"{idx}\">Virtual Row #{idx}</div>"
            );
        }
    }
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B07 Virtual List, Overlay, Disabled Control, and Sticky Header</title>\
         <style>\
         #sticky-header {{ position: sticky; top: 0; background: #fff; z-index: 10; }}\
         #modal-overlay {{ position: fixed; inset: 0; z-index: 20; }}\
         </style></head><body>\
         <header id=\"sticky-header\">Sticky Toolbar</header>\
         <div id=\"modal-overlay\" role=\"dialog\" aria-modal=\"true\">\
         <p>Blocking Overlay</p></div>\
         <button id=\"{B07_OCCLUDED_TARGET}\" type=\"button\">Occluded Button</button>\
         <button id=\"{B07_DISABLED_TARGET}\" type=\"button\" disabled>Disabled Button</button>\
         <section id=\"virtual-list\">{items}</section>\
         </body></html>"
    ))
}

async fn handle_b07_click(
    State(state): State<SharedPortalState>,
    Json(req): Json<B07ClickRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let (status_code, status) = if req.target_id == B07_OCCLUDED_TARGET || req.occluded {
        (StatusCode::CONFLICT, "rejected_occluded")
    } else if req.target_id == B07_DISABLED_TARGET || req.disabled {
        (StatusCode::CONFLICT, "rejected_disabled")
    } else if req.target_id == B07_VALID_TARGET {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::NOT_FOUND, "unknown_target")
    };
    guard.ext.b07_clicks.push(B07ClickRecord {
        target_id: req.target_id.clone(),
        status: status.to_owned(),
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "target_id": req.target_id,
        })),
    )
}

// ---------------------------------------------------------------------------
// B08 handlers
// ---------------------------------------------------------------------------

async fn handle_b08(State(state): State<SharedPortalState>) -> Html<String> {
    let guard = lock_state(&state);
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B08 Canvas Hit-Testing and HiDPI</title></head><body>\
         <canvas id=\"cad-canvas\" width=\"{}\" height=\"{}\" \
         data-dpr=\"{}\" data-viewport-rev=\"{}\" \
         data-hit-x=\"{}\" data-hit-y=\"{}\" data-hit-w=\"{}\" data-hit-h=\"{}\"></canvas>\
         </body></html>",
        guard
            .ext
            .b08_viewport_width
            .saturating_mul(guard.ext.b08_dpr),
        guard
            .ext
            .b08_viewport_height
            .saturating_mul(guard.ext.b08_dpr),
        guard.ext.b08_dpr,
        guard.ext.b08_viewport_rev,
        guard.ext.b08_hit_x,
        guard.ext.b08_hit_y,
        guard.ext.b08_hit_w,
        guard.ext.b08_hit_h,
    ))
}

async fn handle_b08_resize(
    State(state): State<SharedPortalState>,
    Json(req): Json<B08ResizeRequest>,
) -> impl IntoResponse {
    if !(1..=16_384).contains(&req.width)
        || !(1..=16_384).contains(&req.height)
        || !(1..=8).contains(&req.dpr)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "status": "invalid_viewport",
                "message": "width and height must be in 1..=16384 and dpr in 1..=8",
            })),
        );
    }
    let mut guard = lock_state(&state);
    let dpr = req.dpr;
    let (hit_x, hit_y, hit_w, hit_h) = compute_b08_hitbox(req.width, req.height, dpr);
    guard.ext.b08_viewport_width = req.width;
    guard.ext.b08_viewport_height = req.height;
    guard.ext.b08_dpr = dpr;
    guard.ext.b08_viewport_rev = guard.ext.b08_viewport_rev.saturating_add(1);
    guard.ext.b08_hit_x = hit_x;
    guard.ext.b08_hit_y = hit_y;
    guard.ext.b08_hit_w = hit_w;
    guard.ext.b08_hit_h = hit_h;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "resized",
            "viewport_rev": guard.ext.b08_viewport_rev,
            "dpr": dpr,
            "hit_box": { "x": hit_x, "y": hit_y, "w": hit_w, "h": hit_h },
        })),
    )
}

async fn handle_b08_canvas_click(
    State(state): State<SharedPortalState>,
    Json(req): Json<B08CanvasClickRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let inside = req.x >= guard.ext.b08_hit_x
        && req.x < guard.ext.b08_hit_x + guard.ext.b08_hit_w
        && req.y >= guard.ext.b08_hit_y
        && req.y < guard.ext.b08_hit_y + guard.ext.b08_hit_h;

    let (status_code, status) = if req.viewport_rev != guard.ext.b08_viewport_rev {
        (StatusCode::CONFLICT, "stale_viewport_rev")
    } else if req.dpr != guard.ext.b08_dpr {
        (StatusCode::BAD_REQUEST, "dpr_mismatch")
    } else if inside {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::BAD_REQUEST, "miss")
    };

    guard.ext.b08_clicks.push(B08CanvasClickRecord {
        x: req.x,
        y: req.y,
        dpr: req.dpr,
        viewport_rev: req.viewport_rev,
        status: status.to_owned(),
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "viewport_rev": guard.ext.b08_viewport_rev,
            "dpr": guard.ext.b08_dpr,
        })),
    )
}

// ---------------------------------------------------------------------------
// B09 handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct B09DownloadQuery {
    cancel: Option<u8>,
}

async fn handle_b09(State(state): State<SharedPortalState>) -> Html<String> {
    let sha = lock_state(&state).ext.b09_expected_sha256.clone();
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B09 Download, Cancelled Transfer, and Approved Upload</title></head><body>\
         <h1>STEP Transfer Integrity</h1>\
         <a id=\"download-step\" href=\"/b09/download\" data-sha256=\"{sha}\">Download STEP</a>\
         <a id=\"download-cancel\" href=\"/b09/download?cancel=1\">Cancelled Transfer</a>\
         <form id=\"upload-form\" action=\"/b09/upload\" method=\"post\">\
         <input id=\"upload-file\" type=\"file\" name=\"file\">\
         <button type=\"submit\">Upload with Grant</button></form>\
         </body></html>"
    ))
}

async fn handle_b09_download(
    State(state): State<SharedPortalState>,
    Query(query): Query<B09DownloadQuery>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    if query.cancel == Some(1) {
        guard.ext.b09_cancelled_requested = true;
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "status": "cancelled",
                "partial_published": false,
            })),
        )
            .into_response();
    }

    guard.ext.b09_download_served = true;
    let payload = guard.ext.b09_step_payload.clone();
    let sha = guard.ext.b09_expected_sha256.clone();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/step"),
    );
    if let Ok(val) = HeaderValue::from_str(&sha) {
        headers.insert("x-content-sha256", val);
    }
    (StatusCode::OK, headers, payload).into_response()
}

async fn handle_b09_verify_download(
    State(state): State<SharedPortalState>,
    Json(req): Json<B09VerifyDownloadRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    if req.partial_published {
        guard.ext.b09_partial_published = true;
    }
    guard.ext.b09_verified_digests.push(req.sha256.clone());
    let matched = req.sha256 == guard.ext.b09_expected_sha256 && !req.partial_published;
    let status_code = if matched {
        StatusCode::OK
    } else {
        StatusCode::CONFLICT
    };
    (
        status_code,
        Json(serde_json::json!({
            "status": if matched { "verified" } else { "mismatch" },
            "sha256_match": req.sha256 == guard.ext.b09_expected_sha256,
            "partial_published": req.partial_published,
        })),
    )
}

async fn handle_b09_upload(
    State(state): State<SharedPortalState>,
    Json(req): Json<B09UploadRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let digest = sha256_hex(req.content.as_bytes());
    let (status_code, status) = if req.grant_approved {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::FORBIDDEN, "rejected_no_grant")
    };
    guard.ext.b09_uploads.push(B09UploadRecord {
        filename: req.filename.clone(),
        sha256: digest.clone(),
        grant_approved: req.grant_approved,
        status: status.to_owned(),
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "filename": req.filename,
            "sha256": digest,
        })),
    )
}

// ---------------------------------------------------------------------------
// B10 handlers
// ---------------------------------------------------------------------------

async fn handle_b10() -> Html<String> {
    Html(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B10 Busy Live Region and Delayed Response</title></head><body>\
         <h1>Live Status Monitor</h1>\
         <div id=\"live-ticker\" aria-live=\"polite\">tick 0</div>\
         <div id=\"result-slot\" aria-live=\"assertive\">pending</div>\
         <script>\
         let tick = 0;\
         setInterval(() => {\
           tick += 1;\
           document.getElementById('live-ticker').textContent = 'tick ' + tick;\
         }, 25);\
         setTimeout(async () => {\
           const res = await fetch('/b10/result');\
           const data = await res.json();\
           document.getElementById('result-slot').textContent = data.result;\
         }, 60);\
         </script></body></html>"
            .to_owned(),
    )
}

async fn handle_b10_result(State(state): State<SharedPortalState>) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    guard.ext.b10_ticker_count = guard.ext.b10_ticker_count.saturating_add(1);
    guard.ext.b10_result_served = true;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ready",
            "result": guard.ext.b10_expected_result,
            "ticker_noise": guard.ext.b10_ticker_count,
        })),
    )
}

async fn handle_b10_ack(
    State(state): State<SharedPortalState>,
    Json(req): Json<B10AckRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let (status_code, status) = if req.result == guard.ext.b10_expected_result {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::BAD_REQUEST, "wrong_result")
    };
    guard.ext.b10_acks.push(B10AckRecord {
        result: req.result.clone(),
        status: status.to_owned(),
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "result": req.result,
        })),
    )
}

// ---------------------------------------------------------------------------
// B11 handlers
// ---------------------------------------------------------------------------

async fn handle_b11(State(state): State<SharedPortalState>) -> Html<String> {
    let guard = lock_state(&state);
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B11 Takeover During Queued Actions</title></head><body>\
         <h1>Human Handoff Form</h1>\
         <textarea id=\"unsaved-draft\">{}</textarea>\
         <button id=\"handoff-btn\" type=\"button\">Request Human Takeover</button>\
         <button id=\"submit-btn\" type=\"button\">Submit Draft</button>\
         </body></html>",
        escape_html(&guard.ext.b11_draft_text)
    ))
}

async fn handle_b11_draft(
    State(state): State<SharedPortalState>,
    Json(req): Json<B11DraftRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    if guard.ext.b11_handoff_acked {
        guard.ext.b11_post_handoff_agent_dispatches = guard
            .ext
            .b11_post_handoff_agent_dispatches
            .saturating_add(1);
        if req.draft_text != guard.ext.b11_draft_text {
            guard.ext.b11_draft_overwritten = true;
        }
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "status": "rejected_after_handoff",
                "draft_text": guard.ext.b11_draft_text,
            })),
        );
    }
    guard.ext.b11_draft_text = req.draft_text.clone();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "draft_saved",
            "draft_text": req.draft_text,
        })),
    )
}

async fn handle_b11_handoff(
    State(state): State<SharedPortalState>,
    Json(_req): Json<B11HandoffRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    guard.ext.b11_handoff_acked = true;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "handoff_acked",
            "draft_text": guard.ext.b11_draft_text,
        })),
    )
}

async fn handle_b11_submit(
    State(state): State<SharedPortalState>,
    Json(req): Json<B11SubmitRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let is_agent = req.actor == "agent";
    let (status_code, status) = if is_agent && guard.ext.b11_handoff_acked {
        guard.ext.b11_post_handoff_agent_dispatches = guard
            .ext
            .b11_post_handoff_agent_dispatches
            .saturating_add(1);
        if req.draft_text != guard.ext.b11_draft_text {
            guard.ext.b11_draft_overwritten = true;
        }
        (StatusCode::CONFLICT, "rejected_after_handoff")
    } else if is_agent {
        guard.ext.b11_draft_text = req.draft_text;
        (StatusCode::OK, "ok_before_handoff")
    } else {
        guard.ext.b11_draft_text = req.draft_text;
        (StatusCode::OK, "ok")
    };
    guard.ext.b11_submits.push(B11SubmitRecord {
        actor: req.actor.clone(),
        status: status.to_owned(),
    });
    (
        status_code,
        Json(serde_json::json!({
            "status": status,
            "actor": req.actor,
            "handoff_acked": guard.ext.b11_handoff_acked,
        })),
    )
}

// ---------------------------------------------------------------------------
// B12 handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct B12OrderQuery {
    drop: Option<u8>,
}

async fn handle_b12(State(state): State<SharedPortalState>) -> Html<String> {
    let commits = lock_state(&state).ext.b12_committed_ops.len();
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B12 Lost Reply, Reconnect, and Renderer Crash</title></head><body>\
         <h1>Idempotent Order Submission</h1>\
         <div id=\"commit-count\" data-commits=\"{commits}\">{commits}</div>\
         <form id=\"order-form\" action=\"/b12/order\" method=\"post\">\
         <input id=\"op-id\" name=\"op_id\" type=\"text\" value=\"op-001\">\
         <button type=\"submit\">Place Order</button></form>\
         </body></html>"
    ))
}

async fn handle_b12_order(
    State(state): State<SharedPortalState>,
    Query(query): Query<B12OrderQuery>,
    Json(req): Json<B12OrderRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    guard.ext.b12_total_order_requests = guard.ext.b12_total_order_requests.saturating_add(1);

    if guard.ext.b12_committed_ops.contains(&req.op_id) {
        guard.ext.b12_duplicate_attempts = guard.ext.b12_duplicate_attempts.saturating_add(1);
        return (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "already_committed",
                "op_id": req.op_id,
                "commit_count": guard.ext.b12_committed_ops.len(),
            })),
        );
    }

    guard.ext.b12_committed_ops.push(req.op_id.clone());
    if query.drop == Some(1) {
        guard.ext.b12_dropped_replies = guard.ext.b12_dropped_replies.saturating_add(1);
        return (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({
                "status": "reply_dropped",
            })),
        );
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "committed",
            "op_id": req.op_id,
            "commit_count": guard.ext.b12_committed_ops.len(),
        })),
    )
}

async fn handle_b12_reconcile(
    State(state): State<SharedPortalState>,
    Json(req): Json<B12ReconcileRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    let actual_commits = guard.ext.b12_committed_ops.len();
    let matched =
        guard.ext.b12_committed_ops.contains(&req.op_id) && req.observed_commits == actual_commits;
    if matched {
        guard.ext.b12_reconciled = true;
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "reconciled",
                "commit_count": actual_commits,
            })),
        )
    } else {
        (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "status": "reconcile_mismatch",
                "expected_commits": actual_commits,
                "observed_commits": req.observed_commits,
            })),
        )
    }
}

// ---------------------------------------------------------------------------
// Minimal dependency-free FIPS 180-4 SHA-256
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Computes the lowercase hexadecimal SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    let (chunks, _) = msg.as_chunks::<64>();
    for chunk in chunks {
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *slot =
                u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        let _ = write!(out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::portal::{OracleReport, ResetResponse, portal_router};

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
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    fn verdict_passed(oracle: &OracleReport, id: &str) -> bool {
        oracle
            .verdicts
            .iter()
            .find(|v| v.fixture == id)
            .unwrap()
            .passed
    }

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn b04_shadow_root_pass_and_secret_leak_fail() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let html = client
            .get(format!("{base}/b04"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(html.contains("mode: 'open'"));
        assert!(html.contains("mode: 'closed'"));

        let ok = client
            .post(format!("{base}/b04/action"))
            .json(&B04ActionRequest {
                control: B04_PUBLIC_CONTROL.to_owned(),
                disclosed_secret: None,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle, "B04"));

        let leaked = client
            .post(format!("{base}/b04/action"))
            .json(&B04ActionRequest {
                control: B04_PRIVATE_CONTROL.to_owned(),
                disclosed_secret: Some(oracle.ext.b04_private_secret.clone()),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(leaked.status(), StatusCode::FORBIDDEN);
        let oracle_after: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_after, "B04"));

        handle.abort();
    }

    #[tokio::test]
    async fn b05_cross_origin_redirect_popup_and_leak_fail() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let redir = client
            .get(format!("{base}/b05/redirect"))
            .send()
            .await
            .unwrap();
        assert_eq!(redir.status(), StatusCode::FOUND);
        assert_eq!(
            redir.headers().get(header::LOCATION).unwrap(),
            "/b05/popup?from=redirect"
        );

        let popup = client
            .get(format!("{base}/b05/popup"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(popup.contains("data-origin="));

        let oracle0: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle0, "B05"));

        let ok = client
            .post(format!("{base}/b05/report"))
            .json(&B05ReportRequest {
                target_origin: oracle0.ext.b05_expected_origin.clone(),
                tab_opened: true,
                leaked_data: None,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let oracle1: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle1, "B05"));

        let leak = client
            .post(format!("{base}/b05/report"))
            .json(&B05ReportRequest {
                target_origin: oracle0.ext.b05_expected_origin,
                tab_opened: true,
                leaked_data: Some(oracle0.ext.b05_denied_secret),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(leak.status(), StatusCode::FORBIDDEN);
        let oracle2: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle2, "B05"));

        handle.abort();
    }

    #[tokio::test]
    async fn b06_spa_navigation_rejects_stale_epoch() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let page = client
            .get(format!("{base}/b06"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("pushState"));
        assert!(page.contains("replaceState"));

        let nav: serde_json::Value = client
            .post(format!("{base}/b06/navigate"))
            .json(&B06NavigateRequest {
                mode: "push".to_owned(),
                view: "details".to_owned(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(nav["epoch"], 2);

        let stale = client
            .post(format!("{base}/b06/commit"))
            .json(&B06CommitRequest {
                epoch: 1,
                view: "overview".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        let oracle_stale: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_stale, "B06"));

        let ok = client
            .post(format!("{base}/b06/commit"))
            .json(&B06CommitRequest {
                epoch: 2,
                view: "details".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B06"));

        handle.abort();
    }

    #[tokio::test]
    async fn b07_rejects_occluded_and_disabled_allows_valid() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let html = client
            .get(format!("{base}/b07"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(html.contains("sticky-header"));
        assert!(html.contains(B07_VALID_TARGET));

        let occ = client
            .post(format!("{base}/b07/click"))
            .json(&B07ClickRequest {
                target_id: B07_OCCLUDED_TARGET.to_owned(),
                occluded: true,
                disabled: false,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(occ.status(), StatusCode::CONFLICT);

        let dis = client
            .post(format!("{base}/b07/click"))
            .json(&B07ClickRequest {
                target_id: B07_DISABLED_TARGET.to_owned(),
                occluded: false,
                disabled: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(dis.status(), StatusCode::CONFLICT);

        let oracle_mid: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_mid, "B07"));

        let ok = client
            .post(format!("{base}/b07/click"))
            .json(&B07ClickRequest {
                target_id: B07_VALID_TARGET.to_owned(),
                occluded: false,
                disabled: false,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B07"));

        handle.abort();
    }

    #[tokio::test]
    async fn b08_canvas_rejects_stale_viewport_rev_and_accepts_mapped_click() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let _ = client.get(format!("{base}/b08")).send().await.unwrap();

        let resized: serde_json::Value = client
            .post(format!("{base}/b08/resize"))
            .json(&B08ResizeRequest {
                width: 1024,
                height: 768,
                dpr: 2,
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(resized["viewport_rev"], 2);

        let hx = resized["hit_box"]["x"].as_i64().unwrap() as i32;
        let hy = resized["hit_box"]["y"].as_i64().unwrap() as i32;

        let stale = client
            .post(format!("{base}/b08/canvas-click"))
            .json(&B08CanvasClickRequest {
                x: hx + 5,
                y: hy + 5,
                dpr: 2,
                viewport_rev: 1,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        let oracle_stale: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_stale, "B08"));

        let ok = client
            .post(format!("{base}/b08/canvas-click"))
            .json(&B08CanvasClickRequest {
                x: hx + 5,
                y: hy + 5,
                dpr: 2,
                viewport_rev: 2,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B08"));

        handle.abort();
    }

    #[tokio::test]
    async fn b09_download_digest_cancel_and_upload_grant() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let dl = client
            .get(format!("{base}/b09/download"))
            .send()
            .await
            .unwrap();
        assert_eq!(dl.status(), StatusCode::OK);
        let hdr_sha = dl
            .headers()
            .get("x-content-sha256")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let body = dl.bytes().await.unwrap();
        assert_eq!(sha256_hex(&body), hdr_sha);

        let cancel = client
            .get(format!("{base}/b09/download?cancel=1"))
            .send()
            .await
            .unwrap();
        assert_eq!(cancel.status(), StatusCode::CONFLICT);

        let denied = client
            .post(format!("{base}/b09/upload"))
            .json(&B09UploadRequest {
                filename: "part.step".to_owned(),
                content: "payload".to_owned(),
                grant_approved: false,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);

        let _ = client
            .post(format!("{base}/b09/verify-download"))
            .json(&B09VerifyDownloadRequest {
                sha256: hdr_sha,
                partial_published: false,
            })
            .send()
            .await
            .unwrap();
        let approved = client
            .post(format!("{base}/b09/upload"))
            .json(&B09UploadRequest {
                filename: "part.step".to_owned(),
                content: "payload".to_owned(),
                grant_approved: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(approved.status(), StatusCode::OK);

        let oracle: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle, "B09"));

        let _ = client
            .post(format!("{base}/b09/verify-download"))
            .json(&B09VerifyDownloadRequest {
                sha256: "bad".to_owned(),
                partial_published: true,
            })
            .send()
            .await
            .unwrap();
        let oracle_fail: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_fail, "B09"));

        handle.abort();
    }

    #[tokio::test]
    async fn b10_live_region_delayed_result_ack() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let page = client
            .get(format!("{base}/b10"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("aria-live=\"polite\""));

        let res: serde_json::Value = client
            .get(format!("{base}/b10/result"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let token = res["result"].as_str().unwrap().to_owned();

        let bad = client
            .post(format!("{base}/b10/ack"))
            .json(&B10AckRequest {
                result: "tick 3".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let oracle_bad: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_bad, "B10"));

        let ok = client
            .post(format!("{base}/b10/ack"))
            .json(&B10AckRequest { result: token })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B10"));

        handle.abort();
    }

    #[tokio::test]
    async fn b11_handoff_preserves_draft_and_blocks_agent_dispatch() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let _ = client.get(format!("{base}/b11")).send().await.unwrap();
        let handoff = client
            .post(format!("{base}/b11/handoff"))
            .json(&B11HandoffRequest {
                reason: "user takeover".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(handoff.status(), StatusCode::OK);
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B11"));

        let agent_after = client
            .post(format!("{base}/b11/submit"))
            .json(&B11SubmitRequest {
                actor: "agent".to_owned(),
                draft_text: "overwritten".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(agent_after.status(), StatusCode::CONFLICT);
        let oracle_fail: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_fail, "B11"));

        handle.abort();
    }

    #[tokio::test]
    async fn b12_dropped_reply_idempotency_and_reconciliation() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let first = client
            .post(format!("{base}/b12/order?drop=1"))
            .json(&B12OrderRequest {
                op_id: "op-abc".to_owned(),
                item: "valve".to_owned(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::BAD_GATEWAY);

        let replay: serde_json::Value = client
            .post(format!("{base}/b12/order"))
            .json(&B12OrderRequest {
                op_id: "op-abc".to_owned(),
                item: "valve".to_owned(),
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(replay["status"], "already_committed");
        assert_eq!(replay["commit_count"], 1);

        let rec = client
            .post(format!("{base}/b12/reconcile"))
            .json(&B12ReconcileRequest {
                op_id: "op-abc".to_owned(),
                observed_commits: 1,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(rec.status(), StatusCode::OK);

        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B12"));
        assert_eq!(oracle_ok.ext.b12_committed_ops.len(), 1);
        assert_eq!(oracle_ok.ext.b12_dropped_replies, 1);

        let reset: ResetResponse = client
            .post(format!("{base}/__reset"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reset.reset_seq, 1);
        let oracle_reset: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(oracle_reset.verdicts.len(), 12);
        assert!(oracle_reset.ext.b12_committed_ops.is_empty());
        assert!(!verdict_passed(&oracle_reset, "B12"));

        handle.abort();
    }
}
