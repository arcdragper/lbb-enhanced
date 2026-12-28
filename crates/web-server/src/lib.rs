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
use bridge_core::{
    BridgeConfig, BridgeEvent, BridgeServer, ProxyConfig, SafetyMode, SessionGate, TcpBridgeProxy,
};
use lbb_proto::{DEFAULT_BRIDGE_PORT, DEFAULT_LASER_RX_PORT, DEFAULT_LASER_TX_PORT};
use ruida_proto::DEFAULT_MAGIC;
use serde::{Deserialize, Serialize};
use telemetry::{PushConfig, TelemetryPusher};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch, Notify, RwLock};
use tracing::{info, warn};

use crate::poller::run_read_only_poller;
use crate::routes::build_router;
use crate::state::{AppState, TelemetrySnapshot, WsMessage};

/// Selects how `lbb-enhanced` talks to the laser controller.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum TelemetryBackend {
    /// Talk TCP `:5005` through an existing upstream LightBurn Bridge (e.g. Raspberry Pi).
    UpstreamBridge { target: SocketAddr },
    /// Talk directly to a Ruida controller over wired Ethernet UDP (`:50200` / `:40200`)
    /// — **zero Raspberry Pi Bridge required**! Automatically runs the native Rust
    /// `BridgeServer` on `bridge_listen_addr` sharing `SessionGate` with the idle poller.
    DirectRuida {
        laser_ip: IpAddr,
        tx_port: u16,
        rx_port: u16,
        local_udp_bind_ip: IpAddr,
    },
}

impl TelemetryBackend {
    pub fn display_target(&self) -> String {
        match self {
            Self::UpstreamBridge { target } => target.to_string(),
            Self::DirectRuida {
                laser_ip, tx_port, ..
            } => format!("{laser_ip}:{tx_port} (direct UDP)"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebServerConfig {
    /// Address to serve the HTTP/WebSocket dashboard on (e.g. `127.0.0.1:8080` or `0.0.0.0:8080`).
    pub web_listen_addr: SocketAddr,
    /// Laser transport backend (either upstream Pi Bridge or direct wired Ruida UDP).
    pub backend: TelemetryBackend,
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
    /// Optional local TCP address (e.g. `0.0.0.0:5005`) to listen for LightBurn Desktop.
    /// - In `UpstreamBridge` mode: runs transparent `TcpBridgeProxy` + passive `.rd` DPI.
    /// - In `DirectRuida` mode: runs native `BridgeServer` (full LightBurn Bridge replacement!) + passive `.rd` DPI.
    pub proxy_listen_addr: Option<SocketAddr>,
    /// Safety mode for the TCP `:5005` bridge/proxy listener (`ReadOnly` by default).
    pub proxy_safety_mode: SafetyMode,
}

impl Default for WebServerConfig {
    fn default() -> Self {
        Self {
            web_listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            backend: TelemetryBackend::UpstreamBridge {
                target: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DEFAULT_BRIDGE_PORT),
            },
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

/// Start the embedded Web UI + API server, read-only telemetry poller, and optional
/// native LightBurn Bridge (`DirectRuida`) or transparent proxy (`UpstreamBridge`).
pub async fn run_web_server(
    cfg: WebServerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
    bound_tx: Option<tokio::sync::oneshot::Sender<SocketAddr>>,
) -> Result<()> {
    let (ws_tx, _) = broadcast::channel::<WsMessage>(128);
    let gate = SessionGate::new();
    let target_label = cfg.backend.display_target();
    let mut initial = TelemetrySnapshot::new(
        target_label.clone(),
        cfg.ruida_magic,
        cfg.poll_interval_ms,
        cfg.start_paused,
    );
    initial.proxy_listen = cfg.proxy_listen_addr.map(|a| a.to_string());
    if matches!(cfg.backend, TelemetryBackend::DirectRuida { .. }) {
        initial.bridge_reachable = true;
        initial.bridge_version = Some("1.0 (native)".to_string());
    }
    initial.safety_mode = match (&cfg.backend, cfg.proxy_listen_addr, cfg.proxy_safety_mode) {
        (TelemetryBackend::DirectRuida { .. }, Some(_), SafetyMode::Passthrough) => {
            "direct-passthrough".to_string()
        }
        (TelemetryBackend::DirectRuida { .. }, _, SafetyMode::ReadOnly) => {
            "direct-read-only".to_string()
        }
        (TelemetryBackend::UpstreamBridge { .. }, Some(_), SafetyMode::Passthrough) => {
            "proxy-passthrough".to_string()
        }
        _ => "read-only".to_string(),
    };

    let pusher = TelemetryPusher::new(PushConfig {
        loki_push_url: cfg.loki_push_url.clone(),
        vm_import_url: cfg.vm_import_url.clone(),
    });

    let state = Arc::new(AppState {
        backend: cfg.backend.clone(),
        ruida_magic: cfg.ruida_magic,
        io_timeout: Duration::from_millis(cfg.io_timeout_ms),
        offline_interval: Duration::from_millis(cfg.offline_interval_ms.clamp(2000, 300_000)),
        snapshot: RwLock::new(initial),
        ws_tx,
        refresh_notify: Notify::new(),
        pusher,
        gate: Arc::clone(&gate),
    });

    // Optional TCP :5005 bridge/proxy listener sharing `SessionGate` + passive `.rd` DPI.
    let mut bridge_handle = None;
    let mut dpi_consumer_handle = None;
    if let Some(listen_addr) = cfg.proxy_listen_addr {
        let (bridge_tx, bridge_rx) = broadcast::channel::<BridgeEvent>(256);
        let bridge_shutdown = shutdown_rx.clone();

        match cfg.backend {
            TelemetryBackend::UpstreamBridge { target } => {
                let proxy = TcpBridgeProxy::new(
                    ProxyConfig {
                        listen_addr,
                        upstream_bridge: target,
                        ruida_magic: cfg.ruida_magic,
                        safety_mode: cfg.proxy_safety_mode,
                        connect_timeout: Duration::from_millis(cfg.io_timeout_ms),
                    },
                    bridge_tx,
                    Arc::clone(&gate),
                );
                bridge_handle = Some(tokio::spawn(async move {
                    if let Err(e) = proxy.run(bridge_shutdown, None).await {
                        warn!(error = %e, "TCP bridge proxy exited with error");
                    }
                }));
            }
            TelemetryBackend::DirectRuida {
                laser_ip,
                tx_port,
                rx_port,
                local_udp_bind_ip,
            } => {
                let server = BridgeServer::with_shared(
                    BridgeConfig {
                        listen_addr,
                        laser_ip,
                        laser_tx_port: tx_port,
                        laser_rx_port: rx_port,
                        local_udp_bind_ip,
                        ruida_magic: cfg.ruida_magic,
                        safety_mode: cfg.proxy_safety_mode,
                        ..Default::default()
                    },
                    bridge_tx,
                    Arc::clone(&gate),
                );
                bridge_handle = Some(tokio::spawn(async move {
                    if let Err(e) = server.run(bridge_shutdown, None).await {
                        warn!(error = %e, "native direct Ruida BridgeServer exited with error");
                    }
                }));
            }
        }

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
        target = %target_label,
        bridge_listen = ?cfg.proxy_listen_addr,
        safety_mode = ?cfg.proxy_safety_mode,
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
    if let Some(h) = bridge_handle {
        let _ = h.await;
    }
    if let Some(h) = dpi_consumer_handle {
        h.abort();
    }
    let _ = (DEFAULT_LASER_TX_PORT, DEFAULT_LASER_RX_PORT);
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
                    // Immediately refresh live telemetry once LightBurn hands back UDP :40200.
                    state.refresh_notify.notify_one();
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

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_core::ReadOnlyBridgeClient;
    use lbb_proto::{read_frame, write_frame, BridgeFrame, BridgeVersion};
    use lbb_sim::{MockRuidaController, SimState};
    use ruida_proto::{encode_u35, SwizzleCodec};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn direct_ruida_unified_daemon_polls_and_relays_jobs_without_udp_collision() {
        // Reserve ephemeral UDP reply port and TCP bridge port on localhost.
        let udp_probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let rx_port = udp_probe.local_addr().unwrap().port();
        drop(udp_probe);

        let tcp_probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let bridge_port = tcp_probe.local_addr().unwrap().port();
        drop(tcp_probe);

        let sim = MockRuidaController::spawn(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), rx_port),
            SimState::default(),
        )
        .await
        .unwrap();

        let bridge_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), bridge_port);
        let cfg = WebServerConfig {
            web_listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            backend: TelemetryBackend::DirectRuida {
                laser_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                tx_port: sim.rx_addr().port(),
                rx_port,
                local_udp_bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            ruida_magic: DEFAULT_MAGIC,
            poll_interval_ms: 300,
            offline_interval_ms: 2000,
            io_timeout_ms: 2000,
            start_paused: false,
            loki_push_url: None,
            vm_import_url: None,
            proxy_listen_addr: Some(bridge_addr),
            proxy_safety_mode: SafetyMode::Passthrough,
        };

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (web_bound_tx, web_bound_rx) = tokio::sync::oneshot::channel();
        let srv_handle = tokio::spawn(run_web_server(cfg, shutdown_rx, Some(web_bound_tx)));
        let web_addr = web_bound_rx.await.unwrap();

        let http = reqwest::Client::new();

        // 1. Wait briefly for direct UDP poller to populate snapshot + Prometheus /metrics.
        let mut snap: TelemetrySnapshot = loop {
            let s: TelemetrySnapshot = http
                .get(format!("http://{web_addr}/api/snapshot"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if s.laser_up && s.laser.mainboard_version.is_some() {
                break s;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };

        assert_eq!(snap.safety_mode, "direct-passthrough");
        assert!(snap.bridge_reachable);
        assert_eq!(
            snap.laser.mainboard_version.as_deref(),
            Some("LBB-SIM-RDC6442G")
        );

        let metrics_text = http
            .get(format!("http://{web_addr}/metrics"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            metrics_text.contains("lbb_laser_up{")
                && metrics_text.contains("controller=\"LBB-SIM-RDC6442G\"} 1"),
            "expected lbb_laser_up=1 in metrics:\n{metrics_text}"
        );
        assert!(
            metrics_text.contains("lbb_bridge_reachable{")
                && metrics_text.contains("version=\"1.0 (native)\"} 1"),
            "expected lbb_bridge_reachable=1 in metrics:\n{metrics_text}"
        );

        // 2. Connect as LightBurn Desktop to native TCP :5005 BridgeServer while poller is running.
        let bridge_client = ReadOnlyBridgeClient::new(bridge_addr, Duration::from_secs(2));
        let probe = bridge_client.probe().await.unwrap();
        assert_eq!(probe.version, BridgeVersion::V1_0);

        // 3. Stream a synthetic `.rd` job through the native BridgeServer and confirm DPI + SessionGate.
        let codec = SwizzleCodec::default();
        let mut tcp = TcpStream::connect(bridge_addr).await.unwrap();
        let mut rd = Vec::new();
        rd.extend_from_slice(&[0xD8, 0x12]); // Start job
        rd.extend_from_slice(&[0xCA, 0x01, 0x00]); // Layer 0
        rd.push(0x88);
        rd.extend_from_slice(&encode_u35(20_000)); // MoveTo (20 mm, 20 mm)
        rd.extend_from_slice(&encode_u35(20_000));
        rd.push(0xA8);
        rd.extend_from_slice(&encode_u35(120_000)); // CutTo (120 mm, 20 mm) -> 100 mm cut
        rd.extend_from_slice(&encode_u35(20_000));
        rd.push(0xD7); // EOF

        let wire = codec.encode_udp_packet(&rd);
        write_frame(&mut tcp, &BridgeFrame::laser(wire).unwrap())
            .await
            .unwrap();
        let reply = read_frame(&mut tcp).await.unwrap();
        assert_eq!(reply.payload.as_ref(), &[codec.ack_wire_byte()]);
        drop(tcp);

        // 4. Verify `/api/snapshot` recorded the completed DPI job and resumed polling cleanly.
        for _ in 0..40 {
            snap = http
                .get(format!("http://{web_addr}/api/snapshot"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if snap.dpi_jobs_completed >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        assert_eq!(snap.dpi_jobs_completed, 1);
        assert_eq!(snap.recent_jobs.len(), 1);
        assert!((snap.recent_jobs[0].cut_distance_mm - 100.0).abs() < 0.01);

        let _ = shutdown_tx.send(true);
        srv_handle.await.unwrap().unwrap();
        sim.shutdown().await;
    }
}
