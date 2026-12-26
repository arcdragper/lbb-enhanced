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
use bridge_core::{BridgeEvent, ProxyConfig, SafetyMode, SessionGate, TcpBridgeProxy};
use lbb_proto::DEFAULT_BRIDGE_PORT;
use ruida_proto::DEFAULT_MAGIC;
use serde::{Deserialize, Serialize};
use telemetry::{PushConfig, TelemetryPusher};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch, Notify, RwLock};
use tracing::{info, warn};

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
    /// Optional local TCP address (e.g. `0.0.0.0:5005`) to run the transparent LightBurn Bridge
    /// TCP proxy with passive `.rd` job DPI and automatic idle-poller yielding.
    pub proxy_listen_addr: Option<SocketAddr>,
    /// Safety mode for the optional TCP proxy (`ReadOnly` by default).
    pub proxy_safety_mode: SafetyMode,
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
            proxy_listen_addr: None,
            proxy_safety_mode: SafetyMode::ReadOnly,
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
    let gate = SessionGate::new();
    let mut initial = TelemetrySnapshot::new(
        cfg.bridge_target,
        cfg.ruida_magic,
        cfg.poll_interval_ms,
        cfg.start_paused,
    );
    initial.proxy_listen = cfg.proxy_listen_addr.map(|a| a.to_string());
    initial.safety_mode = if cfg.proxy_listen_addr.is_some() {
        match cfg.proxy_safety_mode {
            SafetyMode::ReadOnly => "read-only".to_string(),
            SafetyMode::Passthrough => "proxy-passthrough".to_string(),
        }
    } else {
        "read-only".to_string()
    };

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
        gate: Arc::clone(&gate),
    });

    // Optional transparent TCP :5005 proxy with passive .rd job DPI & shared SessionGate.
    let mut proxy_handle = None;
    let mut dpi_consumer_handle = None;
    if let Some(proxy_addr) = cfg.proxy_listen_addr {
        let (bridge_tx, bridge_rx) = broadcast::channel::<BridgeEvent>(256);
        let proxy = TcpBridgeProxy::new(
            ProxyConfig {
                listen_addr: proxy_addr,
                upstream_bridge: cfg.bridge_target,
                ruida_magic: cfg.ruida_magic,
                safety_mode: cfg.proxy_safety_mode,
                connect_timeout: Duration::from_millis(cfg.io_timeout_ms),
            },
            bridge_tx,
            Arc::clone(&gate),
        );
        let proxy_shutdown = shutdown_rx.clone();
        proxy_handle = Some(tokio::spawn(async move {
            if let Err(e) = proxy.run(proxy_shutdown, None).await {
                warn!(error = %e, "TCP bridge proxy exited with error");
            }
        }));
        let consumer_state = Arc::clone(&state);
        dpi_consumer_handle = Some(tokio::spawn(async move {
            consume_bridge_events(consumer_state, bridge_rx).await;
        }));
    }

    // Spawn the strictly read-only poller background task (automatically yields via SessionGate).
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
        proxy_listen = ?cfg.proxy_listen_addr,
        proxy_safety = ?cfg.proxy_safety_mode,
        poll_interval_ms = cfg.poll_interval_ms,
        start_paused = cfg.start_paused,
        "lbb-enhanced Web UI & Prometheus /metrics listening"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.changed().await;
        })
        .await
        .context("axum web server error")?;

    let _ = poller_handle.await;
    if let Some(h) = proxy_handle {
        let _ = h.await;
    }
    if let Some(h) = dpi_consumer_handle {
        h.abort();
    }
    Ok(())
}

async fn consume_bridge_events(
    state: Arc<AppState>,
    mut rx: broadcast::Receiver<BridgeEvent>,
) {
    while let Ok(evt) = rx.recv().await {
        let (snap_clone, loki_evt) = {
            let mut snap = state.snapshot.write().await;
            let mut le = None;
            match evt {
                BridgeEvent::ClientConnected { peer } => {
                    snap.lightburn_client_active = true;
                    snap.lightburn_client_peer = Some(peer.to_string());
                    let msg = format!("LightBurn client connected ({peer}) — idle polling yielded");
                    snap.push_event("info", msg.clone());
                    le = Some(snap.make_loki_event("info", "lightburn_connected", msg, None));
                }
                BridgeEvent::ClientDisconnected { peer, reason } => {
                    snap.lightburn_client_active = false;
                    snap.lightburn_client_peer = None;
                    let msg = format!("LightBurn client disconnected ({peer}): {reason}");
                    snap.push_event("info", msg.clone());
                    le = Some(snap.make_loki_event("info", "lightburn_disconnected", msg, None));
                }
                BridgeEvent::CommandBlockedBySafetyMode {
                    peer,
                    payload_len,
                    safety,
                    first_unswizzled_byte,
                } => {
                    let msg = format!(
                        "SAFETY BLOCKED {safety:?} command ({payload_len} B, op={:?}) from {peer}",
                        first_unswizzled_byte.map(|b| format!("0x{b:02X}"))
                    );
                    snap.push_event("warn", msg.clone());
                    le = Some(snap.make_loki_event("warn", "safety_blocked", msg, None));
                }
                BridgeEvent::JobStarted { job } => {
                    let msg = format!(
                        "LightBurn job streaming: '{}' ({} layers)",
                        job.name,
                        job.layers.len()
                    );
                    snap.active_job = Some(job.clone());
                    snap.push_event("ok", msg.clone());
                    le = Some(snap.make_loki_event(
                        "info",
                        "dpi_job_started",
                        msg,
                        Some(serde_json::json!({
                            "job_id": job.id,
                            "job_name": job.name,
                            "layers": job.layers.len(),
                        })),
                    ));
                }
                BridgeEvent::JobUpdated { job } => {
                    snap.active_job = Some(job);
                }
                BridgeEvent::JobFinished { job } => {
                    let msg = format!(
                        "Job '{}' {:?}: {:.2} m cut, {} segments, {} bytes",
                        job.name,
                        job.status,
                        job.cut_distance_mm / 1000.0,
                        job.cut_segment_count,
                        job.bytes_transferred
                    );
                    snap.record_finished_job(job.clone());
                    snap.push_event("ok", msg.clone());
                    le = Some(snap.make_loki_event(
                        "info",
                        "dpi_job_finished",
                        msg,
                        Some(serde_json::json!({
                            "job_id": job.id,
                            "job_name": job.name,
                            "status": job.status,
                            "cut_distance_mm": job.cut_distance_mm,
                            "travel_distance_mm": job.travel_distance_mm,
                            "cut_segments": job.cut_segment_count,
                            "bytes": job.bytes_transferred,
                            "layers": job.layers,
                        })),
                    ));
                }
                _ => {}
            }
            (snap.clone(), le)
        };

        let _ = state.ws_tx.send(WsMessage::Snapshot(snap_clone));
        if let Some(evt) = loki_evt {
            info!(
                event_type = %evt.event_type,
                controller = %evt.controller,
                bridge = %evt.bridge_target,
                "{}",
                evt.message
            );
            if state.pusher.has_loki_push() {
                let pusher = state.pusher.clone();
                tokio::spawn(async move {
                    pusher.push_loki_event(&evt).await;
                });
            }
        }
    }
}
