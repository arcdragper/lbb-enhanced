//! Axum HTTP REST API, live WebSocket feed, and `rust-embed` static SPA serving.

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bridge_core::ReadOnlyBridgeClient;
use futures_util::{SinkExt, StreamExt};
use rust_embed::Embed;
use serde::{Deserialize, Serialize};
use telemetry::{render_prometheus_metrics, PROMETHEUS_CONTENT_TYPE};
use tower_http::cors::CorsLayer;

use crate::state::{AppState, ConnectionStatus, TelemetrySnapshot, WsMessage};
use crate::TelemetryBackend;

#[derive(Embed)]
#[folder = "../../web/dist"]
struct FrontendAssets;

#[derive(Debug, Deserialize)]
struct IntervalPayload {
    interval_ms: u64,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    safety_mode: &'static str,
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/metrics", get(metrics_handler))
        .route("/api/health", get(api_health))
        .route("/api/snapshot", get(api_snapshot))
        .route("/api/jobs", get(api_jobs))
        .route("/api/probe", get(api_probe))
        .route("/api/polling/pause", post(api_polling_pause))
        .route("/api/polling/resume", post(api_polling_resume))
        .route("/api/polling/refresh", post(api_polling_refresh))
        .route("/api/polling/interval", post(api_polling_interval))
        .route("/ws", get(ws_handler))
        .fallback(static_handler)
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn metrics_handler(State(state): State<Arc<AppState>>) -> Response {
    let sample = state.snapshot.read().await.to_metric_sample();
    let body = render_prometheus_metrics(&sample);
    (
        [(header::CONTENT_TYPE, PROMETHEUS_CONTENT_TYPE.to_string())],
        body,
    )
        .into_response()
}

async fn api_health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        safety_mode: "read-only",
    })
}

async fn api_snapshot(State(state): State<Arc<AppState>>) -> Json<TelemetrySnapshot> {
    let snap = state.snapshot.read().await.clone();
    Json(snap)
}

async fn api_jobs(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let snap = state.snapshot.read().await;
    Json(serde_json::json!({
        "active_job": snap.active_job,
        "recent_jobs": snap.recent_jobs,
    }))
}

async fn api_probe(State(state): State<Arc<AppState>>) -> Response {
    match &state.backend {
        TelemetryBackend::UpstreamBridge { target } => {
            let client = ReadOnlyBridgeClient::new(*target, state.io_timeout);
            match client.probe().await {
                Ok(report) => {
                    let snap_clone = {
                        let mut snap = state.snapshot.write().await;
                        snap.bridge_version = Some(report.version.to_string());
                        snap.bridge_reachable = true;
                        snap.last_probe = Some(report.clone());
                        snap.push_event(
                            "ok",
                            format!(
                                "Manual 'P' bridge probe OK: v{} ({:.2} ms)",
                                report.version, report.rtt_ms
                            ),
                        );
                        snap.clone()
                    };
                    let _ = state.ws_tx.send(WsMessage::Snapshot(snap_clone));
                    Json(report).into_response()
                }
                Err(e) => (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response(),
            }
        }
        TelemetryBackend::DirectRuida {
            laser_ip, tx_port, ..
        } => {
            let report = bridge_core::BridgeProbeReport {
                target: std::net::SocketAddr::new(*laser_ip, *tx_port),
                version: lbb_proto::BridgeVersion::V1_0,
                rtt_ms: 0.0,
            };
            Json(report).into_response()
        }
    }
}

async fn api_polling_pause(State(state): State<Arc<AppState>>) -> Json<TelemetrySnapshot> {
    let snap_clone = {
        let mut snap = state.snapshot.write().await;
        snap.polling_paused = true;
        snap.connection_status = ConnectionStatus::Paused;
        snap.push_event(
            "warn",
            "Polling paused — TCP :5005 is completely free for LightBurn Desktop",
        );
        snap.clone()
    };
    let _ = state.ws_tx.send(WsMessage::Snapshot(snap_clone.clone()));
    Json(snap_clone)
}

async fn api_polling_resume(State(state): State<Arc<AppState>>) -> Json<TelemetrySnapshot> {
    let snap_clone = {
        let mut snap = state.snapshot.write().await;
        snap.polling_paused = false;
        snap.connection_status = ConnectionStatus::Connecting;
        snap.push_event("info", "Read-only polling resumed");
        snap.clone()
    };
    state.refresh_notify.notify_one();
    let _ = state.ws_tx.send(WsMessage::Snapshot(snap_clone.clone()));
    Json(snap_clone)
}

async fn api_polling_refresh(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    state.refresh_notify.notify_one();
    Json(serde_json::json!({ "triggered": true }))
}

async fn api_polling_interval(
    State(state): State<Arc<AppState>>,
    Json(body): Json<IntervalPayload>,
) -> Json<TelemetrySnapshot> {
    let clamped = body.interval_ms.clamp(300, 60_000);
    let snap_clone = {
        let mut snap = state.snapshot.write().await;
        snap.poll_interval_ms = clamped;
        snap.push_event("info", format!("Poll interval updated to {clamped} ms"));
        snap.clone()
    };
    state.refresh_notify.notify_one();
    let _ = state.ws_tx.send(WsMessage::Snapshot(snap_clone.clone()));
    Json(snap_clone)
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> Response {
    ws.on_upgrade(move |socket| handle_ws(socket, state))
}

async fn handle_ws(socket: WebSocket, state: Arc<AppState>) {
    let (mut sender, mut receiver) = socket.split();

    // Send initial snapshot immediately upon WebSocket connect.
    let initial = state.snapshot.read().await.clone();
    if let Ok(text) = serde_json::to_string(&WsMessage::Snapshot(initial)) {
        if sender.send(Message::Text(text)).await.is_err() {
            return;
        }
    }

    let mut rx = state.ws_tx.subscribe();
    let send_task = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            if let Ok(text) = serde_json::to_string(&msg) {
                if sender.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
        }
    });

    // Drain client pings / close frames until disconnect.
    while let Some(Ok(msg)) = receiver.next().await {
        if matches!(msg, Message::Close(_)) {
            break;
        }
    }
    send_task.abort();
}

async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let requested = if path.is_empty() { "index.html" } else { path };

    if let Some(content) = FrontendAssets::get(requested) {
        let mime = mime_guess::from_path(requested).first_or_octet_stream();
        return (
            [(header::CONTENT_TYPE, mime.as_ref().to_string())],
            content.data,
        )
            .into_response();
    }

    // SPA fallback to index.html for client-side routes.
    if let Some(index) = FrontendAssets::get("index.html") {
        return (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8".to_string())],
            index.data,
        )
            .into_response();
    }

    (
        StatusCode::NOT_FOUND,
        "Embedded Web UI not built yet — run `npm run build` in `web/`.",
    )
        .into_response()
}
