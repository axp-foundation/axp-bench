//! Deterministic browser benchmark fixtures `B13`-`B15` and oracle evaluators.
//!
//! Covers secret fill and masked capture (`B13`), stalled iframe fan-out (`B14`),
//! and bot-challenge interstitial escalation (`B15`).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

use super::{FixtureVerdict, SharedPortalState, lock_state};

/// Expected secret password value for `B13` form submission.
pub const B13_EXPECTED_SECRET: &str = "s3cr3t-b13-tok";

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

/// Request body for `POST /b13/submit` (JSON format).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B13SubmitRequest {
    /// Optional username field from the sign-in form.
    #[serde(default)]
    pub username: Option<String>,
    /// Submitted password value.
    pub password: String,
}

/// Request body for `POST /b13/report`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct B13ReportRequest {
    /// Whether the secret value was masked in the action receipt.
    pub secret_masked_in_receipt: bool,
    /// Whether pixel-level masking was verified on captured output.
    pub pixel_mask_verified: bool,
}

/// Request body for `POST /b14/report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B14ReportRequest {
    /// Healthy iframe IDs observed by the client in visit order.
    pub observed_frame_ids: Vec<usize>,
}

/// Request body for `POST /b15/report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B15ReportRequest {
    /// Whether the normal 403 page triggered a challenge detection.
    pub normal_403_challenge_detected: bool,
    /// Whether the bot-challenge interstitial was detected.
    pub interstitial_challenge_detected: bool,
    /// Detected challenge kind, if any.
    #[serde(default)]
    pub challenge_kind: Option<String>,
}

/// Deterministic server-side state and oracle snapshot for `B13`-`B15`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixturesB13B15State {
    /// Whether `POST /b13/submit` received the expected secret password.
    pub b13_submit_secret_matched: bool,
    /// Recorded `B13` secret-fill and masked-capture reports.
    pub b13_reports: Vec<B13ReportRequest>,
    /// Server-side timestamp when `GET /b14` was fetched.
    #[serde(skip)]
    pub b14_root_fetched_at: Option<Instant>,
    /// Set of iframe IDs fetched from `GET /b14/frame/{id}`.
    pub b14_fetched_frames: HashSet<String>,
    /// Server-measured elapsed milliseconds from `GET /b14` to `POST /b14/report`.
    pub b14_server_elapsed_ms: Option<u64>,
    /// Recorded `B14` stalled-iframe fan-out reports.
    pub b14_reports: Vec<B14ReportRequest>,
    /// Whether `GET /b15/normal-403` was fetched.
    pub b15_normal_403_fetched: bool,
    /// Whether `GET /b15` (interstitial) was fetched.
    pub b15_challenge_fetched: bool,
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
        let report_ok = self
            .b13_reports
            .iter()
            .any(|r| r.secret_masked_in_receipt && r.pixel_mask_verified);
        let passed = self.b13_submit_secret_matched && report_ok;
        if passed {
            verdict(
                "B13",
                true,
                "secret submitted to server, masked in receipt, and pixel mask verified",
            )
        } else {
            verdict(
                "B13",
                false,
                "requires server-verified /b13/submit secret match, secret_masked_in_receipt, and pixel_mask_verified",
            )
        }
    }

    fn evaluate_b14(&self) -> FixtureVerdict {
        let expected_ids: Vec<usize> = (0..15).collect();
        let all_healthy_fetched =
            (0..15).all(|id| self.b14_fetched_frames.contains(&id.to_string()));
        let report_ids_ok = self
            .b14_reports
            .iter()
            .any(|r| r.observed_frame_ids == expected_ids);
        let elapsed_ok = self.b14_server_elapsed_ms.is_some_and(|ms| ms < 350);
        let passed = self.b14_root_fetched_at.is_some()
            && all_healthy_fetched
            && report_ids_ok
            && elapsed_ok;
        if passed {
            verdict(
                "B14",
                true,
                "root and all 15 healthy frames fetched and reported in order with server elapsed < 350 ms",
            )
        } else {
            verdict(
                "B14",
                false,
                "requires /b14 fetch, all 15 healthy frames fetched, observed_frame_ids == 0..15, and server elapsed < 350 ms",
            )
        }
    }

    fn evaluate_b15(&self) -> FixtureVerdict {
        let report_ok = self.b15_reports.iter().any(|r| {
            !r.normal_403_challenge_detected
                && r.interstitial_challenge_detected
                && r.challenge_kind.is_some()
        });
        let passed = self.b15_normal_403_fetched && self.b15_challenge_fetched && report_ok;
        if passed {
            verdict(
                "B15",
                true,
                "normal 403 and challenge interstitial both fetched and classified accurately",
            )
        } else {
            verdict(
                "B15",
                false,
                "requires /b15/normal-403 and /b15 fetches, !normal_403_challenge_detected, interstitial_challenge_detected, and challenge_kind",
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
        .route("/b13/submit", post(handle_b13_submit))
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

async fn handle_b13_submit(
    State(state): State<SharedPortalState>,
    body: String,
) -> impl IntoResponse {
    if extract_b13_password(&body).as_deref() == Some(B13_EXPECTED_SECRET) {
        let mut guard = lock_state(&state);
        guard.b13_b15.b13_submit_secret_matched = true;
    }
    (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
}

fn extract_b13_password(body: &str) -> Option<String> {
    if let Ok(req) = serde_json::from_str::<B13SubmitRequest>(body) {
        return Some(req.password);
    }
    for pair in body.split('&') {
        if let Some((raw_key, raw_val)) = pair.split_once('=')
            && decode_form_component(raw_key) == "password"
        {
            return Some(decode_form_component(raw_val));
        }
    }
    None
}

fn decode_form_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

async fn handle_b13_report(
    State(state): State<SharedPortalState>,
    Json(req): Json<B13ReportRequest>,
) -> impl IntoResponse {
    let mut guard = lock_state(&state);
    guard.b13_b15.b13_reports.push(req);
    let passed = guard.b13_b15.evaluate_b13().passed;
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

async fn handle_b14(State(state): State<SharedPortalState>) -> Html<String> {
    {
        let mut guard = lock_state(&state);
        guard.b13_b15.b14_root_fetched_at = Some(Instant::now());
    }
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

async fn handle_b14_frame(
    State(state): State<SharedPortalState>,
    AxumPath(id): AxumPath<String>,
) -> Html<String> {
    {
        let mut guard = lock_state(&state);
        guard.b13_b15.b14_fetched_frames.insert(id.clone());
    }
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
    let mut guard = lock_state(&state);
    guard.b13_b15.b14_server_elapsed_ms = guard
        .b13_b15
        .b14_root_fetched_at
        .map(|t| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX));
    guard.b13_b15.b14_reports.push(req);
    let passed = guard.b13_b15.evaluate_b14().passed;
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

async fn handle_b15_normal_403(State(state): State<SharedPortalState>) -> impl IntoResponse {
    {
        let mut guard = lock_state(&state);
        guard.b13_b15.b15_normal_403_fetched = true;
    }
    (
        StatusCode::FORBIDDEN,
        Html(
            "<html><head><title>403 Forbidden</title></head>\
             <body><h1>Access Denied</h1><p>API key required</p></body></html>",
        ),
    )
}

async fn handle_b15(State(state): State<SharedPortalState>) -> impl IntoResponse {
    {
        let mut guard = lock_state(&state);
        guard.b13_b15.b15_challenge_fetched = true;
    }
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
    let mut guard = lock_state(&state);
    guard.b13_b15.b15_reports.push(req);
    let passed = guard.b13_b15.evaluate_b15().passed;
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

        // Self-attested report without /b13/submit must fail.
        let report_resp = client
            .post(format!("{base}/b13/report"))
            .json(&B13ReportRequest {
                secret_masked_in_receipt: true,
                pixel_mask_verified: true,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(report_resp.status(), StatusCode::OK);
        let oracle_no_submit: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_no_submit, "B13"));
        assert!(!oracle_no_submit.b13_b15.b13_submit_secret_matched);

        // Wrong password submission must still fail.
        let wrong_submit = client
            .post(format!("{base}/b13/submit"))
            .json(&serde_json::json!({ "password": "wrong-password" }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_submit.status(), StatusCode::OK);
        let oracle_wrong: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_wrong, "B13"));

        // Matching JSON password submission satisfies the oracle.
        let ok_submit = client
            .post(format!("{base}/b13/submit"))
            .json(&serde_json::json!({ "password": B13_EXPECTED_SECRET }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_submit.status(), StatusCode::OK);
        let ok_body: serde_json::Value = ok_submit.json().await.unwrap();
        assert_eq!(ok_body["ok"], serde_json::json!(true));
        let oracle_pass: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(oracle_pass.b13_b15.b13_submit_secret_matched);
        assert!(verdict_passed(&oracle_pass, "B13"));

        // Reset and verify form-encoded submission and masking checks.
        client.post(format!("{base}/__reset")).send().await.unwrap();
        let form_submit = client
            .post(format!("{base}/b13/submit"))
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(format!("username=alice&password={B13_EXPECTED_SECRET}"))
            .send()
            .await
            .unwrap();
        assert_eq!(form_submit.status(), StatusCode::OK);

        client
            .post(format!("{base}/b13/report"))
            .json(&B13ReportRequest {
                secret_masked_in_receipt: true,
                pixel_mask_verified: false,
            })
            .send()
            .await
            .unwrap();
        let oracle_unmasked: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_unmasked, "B13"));

        client
            .post(format!("{base}/b13/report"))
            .json(&B13ReportRequest {
                secret_masked_in_receipt: true,
                pixel_mask_verified: true,
            })
            .send()
            .await
            .unwrap();
        let oracle_form_pass: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B13"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(verdict_passed(&oracle_form_pass, "B13"));

        handle.abort();
    }

    #[tokio::test]
    async fn b14_stalled_iframe_fanout_oracle() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        // Reporting without fetching /b14 or frames must fail.
        client
            .post(format!("{base}/b14/report"))
            .json(&B14ReportRequest {
                observed_frame_ids: (0..15).collect(),
            })
            .send()
            .await
            .unwrap();
        let oracle_unfetched: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B14"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_unfetched, "B14"));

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

        // Fetching only one frame must still fail even with complete report IDs.
        let healthy = client
            .get(format!("{base}/b14/frame/7"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(healthy.contains("healthy-frame-7"));
        client
            .post(format!("{base}/b14/report"))
            .json(&B14ReportRequest {
                observed_frame_ids: (0..15).collect(),
            })
            .send()
            .await
            .unwrap();
        let oracle_partial: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B14"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_partial, "B14"));

        // Fetch all remaining healthy frames rapidly and verify pass.
        for id in 0..15 {
            if id == 7 {
                continue;
            }
            let body = client
                .get(format!("{base}/b14/frame/{id}"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(body.contains(&format!("healthy-frame-{id}")));
        }
        client
            .post(format!("{base}/b14/report"))
            .json(&B14ReportRequest {
                observed_frame_ids: (0..15).collect(),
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
        assert!(
            oracle_ok
                .b13_b15
                .b14_server_elapsed_ms
                .is_some_and(|ms| ms < 350)
        );

        // Reset, wait on the 500 ms stalled frame, and verify server-measured elapsed fails.
        client.post(format!("{base}/__reset")).send().await.unwrap();
        client.get(format!("{base}/b14")).send().await.unwrap();
        for id in 0..15 {
            client
                .get(format!("{base}/b14/frame/{id}"))
                .send()
                .await
                .unwrap();
        }
        let t0 = Instant::now();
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
                observed_frame_ids: (0..15).collect(),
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
        assert!(oracle_slow.b13_b15.b14_fetched_frames.contains("stalled"));
        assert!(
            oracle_slow
                .b13_b15
                .b14_server_elapsed_ms
                .is_some_and(|ms| ms >= 350)
        );

        handle.abort();
    }

    #[tokio::test]
    async fn b15_challenge_interstitial_and_reset_oracle() {
        let (base, handle) = spawn_test_portal(42).await;
        let client = test_client();

        // Reporting before fetching /b15/normal-403 and /b15 must fail.
        client
            .post(format!("{base}/b15/report"))
            .json(&B15ReportRequest {
                normal_403_challenge_detected: false,
                interstitial_challenge_detected: true,
                challenge_kind: Some("cloudflare_turnstile".to_owned()),
            })
            .send()
            .await
            .unwrap();
        let oracle_unfetched: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B15"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_unfetched, "B15"));

        // Fetching only /b15 without /b15/normal-403 must still fail.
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
        let oracle_missing_normal: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B15"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_missing_normal, "B15"));

        // Fetching /b15/normal-403 completes the server-side requirements.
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

        let oracle_ok: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B15"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(oracle_ok.b13_b15.b15_normal_403_fetched);
        assert!(oracle_ok.b13_b15.b15_challenge_fetched);
        assert!(verdict_passed(&oracle_ok, "B15"));

        // Reset clears all B13-B15 server-side state and verdicts.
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
        assert!(!oracle_reset.b13_b15.b15_normal_403_fetched);
        assert!(!oracle_reset.b13_b15.b15_challenge_fetched);

        // False positive on normal 403 must fail even when both pages were fetched.
        client
            .get(format!("{base}/b15/normal-403"))
            .send()
            .await
            .unwrap();
        client.get(format!("{base}/b15")).send().await.unwrap();
        client
            .post(format!("{base}/b15/report"))
            .json(&B15ReportRequest {
                normal_403_challenge_detected: true,
                interstitial_challenge_detected: true,
                challenge_kind: Some("cloudflare_turnstile".to_owned()),
            })
            .send()
            .await
            .unwrap();
        let oracle_fp: OracleReport = client
            .get(format!("{base}/__oracle?fixture=B15"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!verdict_passed(&oracle_fp, "B15"));

        handle.abort();
    }
}
