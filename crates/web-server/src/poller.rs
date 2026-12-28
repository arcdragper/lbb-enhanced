//! Strictly read-only background poller supporting both:
//! - `TelemetryBackend::UpstreamBridge` (TCP `:5005` through an existing Pi Bridge)
//! - `TelemetryBackend::DirectRuida` (direct wired Ethernet UDP `:50200` / `:40200`)
//!
//! Automatically yields via [`bridge_core::SessionGate`] whenever LightBurn Desktop
//! connects to TCP `:5005`, and triggers an instant full 18-register refresh whenever
//! a laser job transitions from `running -> idle`.

use std::sync::Arc;
use std::time::Duration;

use bridge_core::{DirectRuidaClient, ReadOnlyBridgeClient};
use ruida_proto::{ReadOnlyRegister, SwizzleCodec};
use telemetry::render_prometheus_metrics;
use tokio::sync::watch;
use tracing::{debug, info, warn};

use crate::state::{AppState, ConnectionStatus, WsMessage};
use crate::TelemetryBackend;

/// Fast live registers queried on every tick (~10–20 ms total).
const FAST_LIVE_REGISTERS: &[ReadOnlyRegister] = &[
    ReadOnlyRegister::MachineStatus,
    ReadOnlyRegister::PosX,
    ReadOnlyRegister::PosY,
    ReadOnlyRegister::PosZ,
];

/// Full 18-register refresh cadence (every Nth tick, on first tick, after power-on, or right after a job ends).
const FULL_REFRESH_EVERY: u64 = 10;

pub async fn run_read_only_poller(state: Arc<AppState>, mut shutdown_rx: watch::Receiver<bool>) {
    let codec = SwizzleCodec::new(state.ruida_magic);
    let mut tick_idx: u64 = 0;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        let (paused, interval_ms) = {
            let snap = state.snapshot.read().await;
            (snap.polling_paused, snap.poll_interval_ms)
        };

        if paused {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() { break; }
                }
                _ = state.refresh_notify.notified() => {
                    let _ = do_poll_once(&state, &codec, true).await;
                }
            }
            continue;
        }

        let full = tick_idx == 0 || tick_idx % FULL_REFRESH_EVERY == 0;
        let (ok, job_just_finished) = do_poll_once(&state, &codec, full).await;
        let sleep_dur = if ok {
            if job_just_finished {
                // Immediately schedule a full 18-register sync on the next tick (~300 ms)
                // so Previous Job Duration, Work Count, and Tube 1 hours update right away!
                tick_idx = 0;
                Duration::from_millis(300)
            } else {
                tick_idx = tick_idx.wrapping_add(1);
                Duration::from_millis(interval_ms.clamp(300, 60_000))
            }
        } else {
            tick_idx = 0;
            state.offline_interval
        };

        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() { break; }
            }
            _ = state.refresh_notify.notified() => {
                tick_idx = 0;
            }
            _ = tokio::time::sleep(sleep_dur) => {}
        }
    }
}

async fn do_poll_once(
    state: &Arc<AppState>,
    codec: &SwizzleCodec,
    full_refresh: bool,
) -> (bool, bool) {
    // Yield immediately whenever a LightBurn Desktop client owns the bridge/proxy session.
    let Some(_poller_guard) = state.gate.try_acquire_poller() else {
        debug!("skipping read-only poll tick while LightBurn Desktop client is active");
        return (true, false);
    };

    let regs = if full_refresh {
        ReadOnlyRegister::DEFAULT_INSPECT_SET
    } else {
        FAST_LIVE_REGISTERS
    };

    let query_res = match &state.backend {
        TelemetryBackend::UpstreamBridge { target } => {
            let client = ReadOnlyBridgeClient::new(*target, state.io_timeout);
            let need_probe = {
                let snap = state.snapshot.read().await;
                snap.bridge_version.is_none() || !snap.laser_up || !snap.bridge_reachable
            };
            if need_probe {
                match client.probe().await {
                    Ok(report) => {
                        let mut snap = state.snapshot.write().await;
                        let was_reachable = snap.bridge_reachable;
                        let ver = report.version.to_string();
                        snap.bridge_version = Some(ver.clone());
                        snap.bridge_reachable = true;
                        snap.last_probe = Some(report.clone());
                        if !was_reachable {
                            snap.push_event(
                                "ok",
                                format!("Bridge probe OK: v{ver} ({:.2} ms)", report.rtt_ms),
                            );
                        }
                    }
                    Err(e) => {
                        record_error(state, format!("Bridge probe failed: {e}"), false).await;
                        return (false, false);
                    }
                }
            }
            debug!(full_refresh, count = regs.len(), %target, "polling Ruida via upstream bridge");
            client.query_registers(codec, regs).await
        }
        TelemetryBackend::DirectRuida {
            laser_ip,
            tx_port,
            rx_port,
            local_udp_bind_ip,
        } => {
            let client = DirectRuidaClient::new(
                *laser_ip,
                *tx_port,
                *rx_port,
                *local_udp_bind_ip,
                state.io_timeout,
            );
            debug!(full_refresh, count = regs.len(), %laser_ip, "polling Ruida directly over wired UDP");
            client.query_registers(codec, regs).await
        }
    };

    match query_res {
        Ok(outcomes) => {
            let (snapshot_clone, loki_events, prom_push_body, job_just_finished) = {
                let mut snap = state.snapshot.write().await;
                let was_connected = snap.connection_status == ConnectionStatus::Connected;
                let (mut events, finished) = snap.apply_outcomes(&outcomes);
                if !was_connected && !snap.polling_paused {
                    let ver = snap
                        .laser
                        .mainboard_version
                        .clone()
                        .unwrap_or_else(|| "Ruida DSP".to_string());
                    let msg = format!("Connected to controller ({ver})");
                    snap.push_event("ok", msg.clone());
                    events.push(snap.make_loki_event("info", "controller_connected", msg, None));
                }
                let prom = if state.pusher.has_vm_push() {
                    Some(render_prometheus_metrics(&snap.to_metric_sample()))
                } else {
                    None
                };
                (snap.clone(), events, prom, finished)
            };
            let _ = state.ws_tx.send(WsMessage::Snapshot(snapshot_clone));

            for evt in loki_events {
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
            if let Some(prom_text) = prom_push_body {
                let pusher = state.pusher.clone();
                tokio::spawn(async move {
                    pusher.push_vm_metrics(prom_text).await;
                });
            }
            (true, job_just_finished)
        }
        Err(e) => {
            // In DirectRuida mode, `lbb-enhanced` IS the bridge itself so `bridge_reachable` stays true.
            record_error(state, format!("Read-only poll error: {e}"), true).await;
            (false, false)
        }
    }
}

async fn record_error(state: &Arc<AppState>, msg: String, bridge_still_reachable: bool) {
    warn!("{msg}");
    let (snapshot_clone, loki_evt) = {
        let mut snap = state.snapshot.write().await;
        snap.poll_errors += 1;
        snap.bridge_reachable = bridge_still_reachable;
        snap.laser_up = false;
        let is_new = snap.last_error.as_deref() != Some(msg.as_str());
        snap.last_error = Some(msg.clone());
        snap.connection_status = if snap.polling_paused {
            ConnectionStatus::Paused
        } else {
            ConnectionStatus::Error
        };
        let evt = if is_new {
            snap.push_event("error", msg.clone());
            let event_type = if bridge_still_reachable {
                "laser_unreachable"
            } else {
                "bridge_unreachable"
            };
            Some(snap.make_loki_event("error", event_type, msg, None))
        } else {
            None
        };
        (snap.clone(), evt)
    };
    let _ = state.ws_tx.send(WsMessage::Snapshot(snapshot_clone));
    if let Some(evt) = loki_evt {
        if state.pusher.has_loki_push() {
            let pusher = state.pusher.clone();
            tokio::spawn(async move {
                pusher.push_loki_event(&evt).await;
            });
        }
    }
}
