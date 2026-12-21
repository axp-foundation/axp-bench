//! HTTP handlers for fixtures `B01`-`B03`, deterministic reset, and oracle reports.

use std::fmt::Write as _;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use serde::Deserialize;

use super::{
    B01_ROW_COUNT, B02ActionRecord, B02ActionRequest, B03_EXPECTED_ENGLISH, B03_EXPECTED_MALAY,
    B03Submission, OracleReport, ResetResponse, SharedPortalState, lock_state,
};

#[derive(Debug, Deserialize)]
pub(super) struct B01QueryParams {
    sku: Option<String>,
    format: Option<String>,
}

pub(super) async fn handle_b01(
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

pub(super) async fn handle_b01_row(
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

pub(super) async fn handle_b02(State(state): State<SharedPortalState>) -> Html<String> {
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

pub(super) async fn handle_b02_reorder(
    State(state): State<SharedPortalState>,
) -> impl IntoResponse {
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

pub(super) async fn handle_b02_action(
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

pub(super) async fn handle_b03() -> Html<String> {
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

pub(super) async fn handle_b03_submit(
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

pub(super) async fn handle_reset(State(state): State<SharedPortalState>) -> Json<ResetResponse> {
    let mut guard = lock_state(&state);
    Json(guard.reset())
}

pub(super) async fn handle_oracle(State(state): State<SharedPortalState>) -> Json<OracleReport> {
    let guard = lock_state(&state);
    Json(guard.oracle_report())
}

#[cfg(test)]
mod tests {
    use super::super::{
        B01_TARGET_SKU, B02_TARGET_RECORD_ID, CatalogRow, ImeEvent, PortalState, portal_router,
    };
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
        assert_eq!(target.record_id, B02_TARGET_RECORD_ID);
        let stale_token = target.revision_token.clone();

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
        assert_eq!(oracle.verdicts.len(), 15);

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
