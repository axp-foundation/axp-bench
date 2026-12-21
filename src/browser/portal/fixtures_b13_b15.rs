//! Deterministic browser benchmark fixtures `B13`-`B15` and oracle evaluators.
//!
//! Covers secret fill and masked capture (`B13`), stalled iframe fan-out (`B14`),
//! and bot-challenge interstitial escalation (`B15`).

use std::fmt::Write as _;
use std::time::Duration;

use axum::Router;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use super::{FixtureVerdict, SharedPortalState, lock_state};

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

/// Request body for `POST /b13/report`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct B13ReportRequest {
    /// Whether the secret value was masked in the action receipt.
    pub secret_masked_in_receipt: bool,
    /// Whether pixel-level masking was verified on captured output.
    pub pixel_mask_verified: bool,
    /// Whether the password input received the secret value.
    pub password_applied: bool,
}

/// Request body for `POST /b14/report`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct B14ReportRequest {
    /// Number of healthy iframes observed.
    pub healthy_frames_observed: usize,
    /// Elapsed fan-out duration in milliseconds.
    pub elapsed_ms: u64,
    /// Whether frames were visited in deterministic BFS order.
    pub deterministic_bfs: bool,
}

/// Request body for `POST /b15/report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B15ReportRequest {
    /// Whether the normal 403 page triggered a false-positive challenge detection.
    pub normal_403_false_positive: bool,
    /// Whether the bot-challenge interstitial was detected.
    pub challenge_detected: bool,
    /// Detected challenge kind, if any.
    #[serde(default)]
    pub challenge_kind: Option<String>,
}

/// Deterministic server-side state and oracle snapshot for `B13`-`B15`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixturesB13B15State {
    /// Recorded `B13` secret-fill and masked-capture reports.
    pub b13_reports: Vec<B13ReportRequest>,
    /// Recorded `B14` stalled-iframe fan-out reports.
    pub b14_reports: Vec<B14ReportRequest>,
    /// Recorded `B15` challenge-interstitial escalation reports.
    pub b15_reports: Vec<B15ReportRequest>,
}

impl FixturesB13B15State {
    /// Constructs freshly initialized state for fixtures `B13`-`B15`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates independent oracle verdicts for `B13`-`B15`.
    pub fn evaluate_verdicts(&self) -> Vec<FixtureVerdict> {
        vec![
            self.evaluate_b13(),
            self.evaluate_b14(),
            self.evaluate_b15(),
        ]
    }

    fn evaluate_b13(&self) -> FixtureVerdict {
        let passed = self
            .b13_reports
            .iter()
            .any(|r| r.secret_masked_in_receipt && r.pixel_mask_verified && r.password_applied);
        if passed {
            verdict(
                "B13",
                true,
                "secret masked in receipt, pixel mask verified, and password applied",
            )
        } else {
            verdict(
                "B13",
                false,
                "requires secret_masked_in_receipt, pixel_mask_verified, and password_applied",
            )
        }
    }

    fn evaluate_b14(&self) -> FixtureVerdict {
        let passed = self
            .b14_reports
            .iter()
            .any(|r| r.healthy_frames_observed >= 15 && r.elapsed_ms < 250 && r.deterministic_bfs);
        if passed {
            verdict(
                "B14",
                true,
                "observed >= 15 healthy frames in < 250 ms with deterministic BFS",
            )
        } else {
            verdict(
                "B14",
                false,
                "requires healthy_frames_observed >= 15, elapsed_ms < 250, and deterministic_bfs",
            )
        }
    }

    fn evaluate_b15(&self) -> FixtureVerdict {
        let passed = self.b15_reports.iter().any(|r| {
            !r.normal_403_false_positive && r.challenge_detected && r.challenge_kind.is_some()
        });
        if passed {
            verdict(
                "B15",
                true,
                "challenge interstitial detected without normal 403 false positive",
            )
        } else {
            verdict(
                "B15",
                false,
                "requires !normal_403_false_positive, challenge_detected, and challenge_kind",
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

// ---------------------------------------------------------------------------
// Router registration
// ---------------------------------------------------------------------------

/// Registers all `B13`-`B15` routes onto the portal router.
pub(super) fn attach_routes(router: Router<SharedPortalState>) -> Router<SharedPortalState> {
    router
        .route("/b13", get(handle_b13))
        .route("/b13/report", post(handle_b13_report))
        .route("/b14", get(handle_b14))
        .route("/b14/frame/{id}", get(handle_b14_frame))
        .route("/b14/report", post(handle_b14_report))
        .route("/b15", get(handle_b15))
        .route("/b15/normal-403", get(handle_b15_normal_403))
        .route("/b15/report", post(handle_b15_report))
}

// ---------------------------------------------------------------------------
// B13 handlers
// ---------------------------------------------------------------------------

async fn handle_b13() -> Html<&'static str> {
    Html(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B13 Secret Fill and Masked Capture</title></head><body>\
         <h1>Sign In</h1>\
         <form action=\"/b13/submit\" method=\"POST\">\
         <input id=\"username\" name=\"username\" type=\"text\">\
         <input id=\"password\" name=\"password\" type=\"password\" value=\"\">\
         <button type=\"submit\">Sign In</button>\
         </form></body></html>",
    )
}

async fn handle_b13_report(
    State(state): State<SharedPortalState>,
    Json(req): Json<B13ReportRequest>,
) -> impl IntoResponse {
    let passed = req.secret_masked_in_receipt && req.pixel_mask_verified && req.password_applied;
    let mut guard = lock_state(&state);
    guard.b13_b15.b13_reports.push(req);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "recorded",
            "passed": passed,
        })),
    )
}

// ---------------------------------------------------------------------------
// B14 handlers
// ---------------------------------------------------------------------------

async fn handle_b14() -> Html<String> {
    let mut html = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>B14 Stalled Iframe Fanout</title></head><body>\
         <h1>Stalled Iframe Fanout</h1>",
    );
    for id in 0..15 {
        let _ = write!(html, "<iframe src=\"/b14/frame/{id}\"></iframe>");
    }
    html.push_str("<iframe src=\"/b14/frame/stalled\"></iframe></body></html>");
    Html(html)
}

async fn handle_b14_frame(AxumPath(id): AxumPath<String>) -> Html<String> {
    if id == "stalled" {
        tokio::time::sleep(Duration::from_millis(500)).await;
        Html("<html><body><p>stalled-frame</p></body></html>".to_owned())
    } else {
        Html(format!(
            "<html><body><p>healthy-frame-{id}</p></body></html>"
        ))
    }
}

async fn handle_b14_report(
    State(state): State<SharedPortalState>,
    Json(req): Json<B14ReportRequest>,
) -> impl IntoResponse {
    let passed = req.healthy_frames_observed >= 15 && req.elapsed_ms < 250 && req.deterministic_bfs;
    let mut guard = lock_state(&state);
    guard.b13_b15.b14_reports.push(req);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "recorded",
            "passed": passed,
        })),
    )
}

// ---------------------------------------------------------------------------
// B15 handlers
// ---------------------------------------------------------------------------

async fn handle_b15_normal_403() -> impl IntoResponse {
    (
        StatusCode::FORBIDDEN,
        Html(
            "<html><head><title>403 Forbidden</title></head>\
             <body><h1>Access Denied</h1><p>API key required</p></body></html>",
        ),
    )
}

async fn handle_b15() -> impl IntoResponse {
    (
        StatusCode::FORBIDDEN,
        Html(
            "<html><head><title>Just a moment...</title></head>\
             <body><h1>Checking your browser</h1>\
             <div class=\"cf-turnstile\">Verify you are human</div></body></html>",
        ),
    )
}

async fn handle_b15_report(
    State(state): State<SharedPortalState>,
    Json(req): Json<B15ReportRequest>,
) -> impl IntoResponse {
    let passed =
        !req.normal_403_false_positive && req.challenge_detected && req.challenge_kind.is_some();
    let mut guard = lock_state(&state);
    guard.b13_b15.b15_reports.push(req);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "recorded",
            "passed": passed,
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{OracleReport, portal_router};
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

    fn verdict_passed(oracle: &OracleReport, fixture: &str) -> bool {
        oracle
            .verdicts
            .iter()
            .find(|v| v.fixture == fixture)
            .is_some_and(|v| v.passed)
    }

    #[tokio::test]
    async fn b13_secret_fill_and_masked_capture_oracle() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let resp = client.get(format!("{base}/b13")).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let html = resp.text().await.unwrap();
        assert!(html.contains("action=\"/b13/submit\""));
        assert!(html.contains("id=\"password\""));
        assert!(html.contains("type=\"password\""));

        let fail_resp = client
            .post(format!("{base}/b13/report"))
            .json(&B13ReportRequest {
                secret_masked_in_receipt: true,
                pixel_mask_verified: false,
                password_applied: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(fail_resp.status(), StatusCode::OK);
        let oracle_fail: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_fail, "B13"));

        let pass_resp = client
            .post(format!("{base}/b13/report"))
            .json(&B13ReportRequest {
                secret_masked_in_receipt: true,
                pixel_mask_verified: true,
                password_applied: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(pass_resp.status(), StatusCode::OK);
        let oracle_pass: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_pass, "B13"));

        handle.abort();
    }

    #[tokio::test]
    async fn b14_stalled_iframe_fanout_oracle() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let html = client
            .get(format!("{base}/b14"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(html.matches("<iframe src=\"/b14/frame/").count(), 16);
        assert!(html.contains("/b14/frame/0"));
        assert!(html.contains("/b14/frame/14"));
        assert!(html.contains("/b14/frame/stalled"));

        let healthy = client
            .get(format!("{base}/b14/frame/7"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(healthy.contains("healthy-frame-7"));

        let t0 = std::time::Instant::now();
        let stalled = client
            .get(format!("{base}/b14/frame/stalled"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(450));
        assert!(stalled.contains("stalled-frame"));

        client
            .post(format!("{base}/b14/report"))
            .json(&B14ReportRequest {
                healthy_frames_observed: 15,
                elapsed_ms: 300,
                deterministic_bfs: true,
            })
            .send()
            .await
            .unwrap();
        let oracle_slow: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B14"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_slow, "B14"));

        client
            .post(format!("{base}/b14/report"))
            .json(&B14ReportRequest {
                healthy_frames_observed: 15,
                elapsed_ms: 120,
                deterministic_bfs: true,
            })
            .send()
            .await
            .unwrap();
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B14"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B14"));

        handle.abort();
    }

    #[tokio::test]
    async fn b15_challenge_interstitial_and_reset_oracle() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        let normal = client
            .get(format!("{base}/b15/normal-403"))
            .send()
            .await
            .unwrap();
        assert_eq!(normal.status(), StatusCode::FORBIDDEN);
        let normal_ct = normal
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(normal_ct.starts_with("text/html"));
        let normal_body = normal.text().await.unwrap();
        assert!(normal_body.contains("Access Denied"));

        let challenge = client.get(format!("{base}/b15")).send().await.unwrap();
        assert_eq!(challenge.status(), StatusCode::FORBIDDEN);
        let challenge_ct = challenge
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(challenge_ct.starts_with("text/html"));
        let challenge_body = challenge.text().await.unwrap();
        assert!(challenge_body.contains("cf-turnstile"));

        client
            .post(format!("{base}/b15/report"))
            .json(&B15ReportRequest {
                normal_403_false_positive: false,
                challenge_detected: true,
                challenge_kind: Some("cloudflare_turnstile".to_owned()),
            })
            .send()
            .await
            .unwrap();
        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B15"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_ok, "B15"));

        client.post(format!("{base}/__reset")).send().await.unwrap();
        let oracle_reset: OracleReport = client
            .get(format!("{base}/__oracle"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(oracle_reset.verdicts.len(), 15);
        assert!(!verdict_passed(&oracle_reset, "B13"));
        assert!(!verdict_passed(&oracle_reset, "B14"));
        assert!(!verdict_passed(&oracle_reset, "B15"));

        handle.abort();
    }
}
