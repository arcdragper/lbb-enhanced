//! Embedded HTTP + WebSocket server and read-only telemetry poller for `lbb-enhanced`.
//!
//! Compiles the `web/dist` React SPA directly into the Rust binary via `rust-embed`
//! so `lbb-enhanced` remains a single portable executable across all platforms.

pub mod poller;
pub mod routes;
pub mod state;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use lbb_proto::DEFAULT_BRIDGE_PORT;
use ruida_proto::DEFAULT_MAGIC;
use serde::{Deserialize, Serialize};
use telemetry::{PushConfig, TelemetryPusher};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch, Notify, RwLock};
use tracing::info;

use crate::poller::run_read_only_poller;
use crate::routes::build_router;
use crate::state::{AppState, TelemetrySnapshot, WsMessage};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebServerConfig {
    /// Address to serve the HTTP/WebSocket dashboard on (e.g. `127.0.0.1:8080` or `0.0.0.0:8080`).
    pub web_listen_addr: SocketAddr,
    /// Upstream LightBurn Bridge TCP address to poll read-only (e.g. `192.168.5.153:5005`).
    pub bridge_target: SocketAddr,
    /// Ruida swizzle magic byte (default `0x88`).
    pub ruida_magic: u8,
    /// Polling interval in milliseconds when the laser is online (default `2000` ms).
    pub poll_interval_ms: u64,
    /// Backoff polling interval in milliseconds when the laser is powered off (default `15000` ms).
    pub offline_interval_ms: u64,
    /// Per-request I/O timeout in milliseconds (default `3000` ms).
    pub io_timeout_ms: u64,
    /// Whether polling starts paused (e.g. if user wants manual refresh only).
    pub start_paused: bool,
    /// Optional Loki push endpoint (`http://.../loki/api/v1/push`) for off-cluster event shipping.
    pub loki_push_url: Option<String>,
    /// Optional VictoriaMetrics import endpoint (`http://.../api/v1/import/prometheus`).
    pub vm_import_url: Option<String>,
}

impl Default for WebServerConfig {
    fn default() -> Self {
        Self {
            web_listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            bridge_target: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DEFAULT_BRIDGE_PORT),
            ruida_magic: DEFAULT_MAGIC,
            poll_interval_ms: 2000,
            offline_interval_ms: 15_000,
            io_timeout_ms: 3000,
            start_paused: false,
            loki_push_url: None,
            vm_import_url: None,
        }
    }
}

/// Start the embedded Web UI + API server and the strictly read-only telemetry poller.
pub async fn run_web_server(
    cfg: WebServerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
    bound_tx: Option<tokio::sync::oneshot::Sender<SocketAddr>>,
) -> Result<()> {
    let (ws_tx, _) = broadcast::channel::<WsMessage>(128);
    let initial = TelemetrySnapshot::new(
        cfg.bridge_target,
        cfg.ruida_magic,
        cfg.poll_interval_ms,
        cfg.start_paused,
    );

    let pusher = TelemetryPusher::new(PushConfig {
        loki_push_url: cfg.loki_push_url.clone(),
        vm_import_url: cfg.vm_import_url.clone(),
    });

    let state = Arc::new(AppState {
        bridge_target: cfg.bridge_target,
        ruida_magic: cfg.ruida_magic,
        io_timeout: Duration::from_millis(cfg.io_timeout_ms),
        offline_interval: Duration::from_millis(cfg.offline_interval_ms.clamp(2000, 300_000)),
        snapshot: RwLock::new(initial),
        ws_tx,
        refresh_notify: Notify::new(),
        pusher,
    });

    // Spawn the strictly read-only poller background task.
    let poller_state = Arc::clone(&state);
    let poller_shutdown = shutdown_rx.clone();
    let poller_handle = tokio::spawn(async move {
        run_read_only_poller(poller_state, poller_shutdown).await;
    });

    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind(cfg.web_listen_addr)
        .await
        .with_context(|| format!("failed to bind Web UI on {}", cfg.web_listen_addr))?;
    let local_addr = listener.local_addr()?;
    if let Some(tx) = bound_tx {
        let _ = tx.send(local_addr);
    }

    info!(
        url = %format!("http://{local_addr}/"),
        metrics_url = %format!("http://{local_addr}/metrics"),
        bridge = %cfg.bridge_target,
        poll_interval_ms = cfg.poll_interval_ms,
        start_paused = cfg.start_paused,
        "lbb-enhanced Web UI & Prometheus /metrics listening (strictly READ-ONLY mode)"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.changed().await;
        })
        .await
        .context("axum web server error")?;

    let _ = poller_handle.await;
    Ok(())
}
