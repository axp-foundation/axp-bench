use std::net::SocketAddr;

use axum::extract::State;
use axum::response::Html;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::engine::{ClickResult, SquareEngine, TargetView};

#[derive(Debug, Deserialize)]
pub struct ClickPayload {
    pub x: u8,
    pub y: u8,
}

#[derive(Debug, Serialize)]
pub struct ClickApiResponse {
    pub hit: bool,
    pub seq: u64,
    pub reaction_ns: u64,
    pub next: Option<TargetView>,
}

async fn index_html() -> Html<&'static str> {
    Html(GUI_HTML)
}

async fn get_target(State(engine): State<SquareEngine>) -> Json<TargetView> {
    Json(TargetView::from(engine.current_target()))
}

async fn post_click(
    State(engine): State<SquareEngine>,
    Json(payload): Json<ClickPayload>,
) -> Json<ClickApiResponse> {
    match engine.click(payload.x, payload.y) {
        ClickResult::Hit {
            seq,
            reaction_ns,
            next,
        } => Json(ClickApiResponse {
            hit: true,
            seq,
            reaction_ns,
            next: Some(TargetView::from(next)),
        }),
        ClickResult::Miss { expected_seq, .. } => Json(ClickApiResponse {
            hit: false,
            seq: expected_seq,
            reaction_ns: 0,
            next: None,
        }),
    }
}

pub fn router(engine: SquareEngine) -> Router {
    Router::new()
        .route("/", get(index_html))
        .route("/api/target", get(get_target))
        .route("/api/click", post(post_click))
        .with_state(engine)
}

pub async fn serve_gui(
    addr: SocketAddr,
    engine: SquareEngine,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("axp-bench GUI listening on http://{addr}");
    axum::serve(listener, router(engine)).await?;
    Ok(())
}

const GUI_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>AXP 16x16 Reactive Benchmark</title>
<style>
  body { font-family: system-ui, sans-serif; background: #111; color: #eee; display: flex; flex-direction: column; align-items: center; padding: 24px; }
  #grid { display: grid; grid-template-columns: repeat(16, 28px); gap: 2px; margin-top: 16px; }
  .cell { width: 28px; height: 28px; background: #262626; border: 1px solid #333; cursor: pointer; }
  .cell.target { background: #22c55e; border-color: #4ade80; }
  #stats { margin-top: 12px; font-variant-numeric: tabular-nums; }
</style>
</head>
<body>
  <h2>16x16 Reactive Target Benchmark</h2>
  <div id="stats">Loading...</div>
  <div id="grid"></div>
<script>
const grid = document.getElementById('grid');
const stats = document.getElementById('stats');
let hits = 0, misses = 0, current = null;
const cells = [];
for (let y = 0; y < 16; y++) {
  for (let x = 0; x < 16; x++) {
    const el = document.createElement('div');
    el.className = 'cell';
    el.onclick = () => clickCell(x, y);
    grid.appendChild(el);
    cells.push(el);
  }
}
function renderTarget(t) {
  cells.forEach(c => c.classList.remove('target'));
  if (t) {
    cells[t.y * 16 + t.x].classList.add('target');
    current = t;
  }
  stats.textContent = `seq=${t ? t.seq : '-'} hits=${hits} misses=${misses}`;
}
async function refresh() {
  const res = await fetch('/api/target');
  renderTarget(await res.json());
}
async function clickCell(x, y) {
  const res = await fetch('/api/click', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ x, y })
  });
  const data = await res.json();
  if (data.hit) { hits++; renderTarget(data.next); }
  else { misses++; renderTarget(current); }
}
refresh();
</script>
</body>
</html>
"#;
