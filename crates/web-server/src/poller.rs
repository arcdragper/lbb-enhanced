//! Strictly read-only background poller using short, non-blocking TCP sessions
//! so LightBurn Desktop is never starved on the single-session official bridge.

use std::sync::Arc;
use std::time::Duration;

use bridge_core::ReadOnlyBridgeClient;
use ruida_proto::{ReadOnlyRegister, SwizzleCodec};
use telemetry::render_prometheus_metrics;
use tokio::sync::watch;
use tracing::{debug, info, warn};

use crate::state::{AppState, ConnectionStatus, WsMessage};

/// Fast live registers queried on every tick (~20 ms total session time).
const FAST_LIVE_REGISTERS: &[ReadOnlyRegister] = &[
    ReadOnlyRegister::MachineStatus,
    ReadOnlyRegister::PosX,
    ReadOnlyRegister::PosY,
    ReadOnlyRegister::PosZ,
];

/// Full 18-register refresh cadence (every Nth tick, and always on first tick or manual refresh).
const FULL_REFRESH_EVERY: u64 = 10;

pub async fn run_read_only_poller(state: Arc<AppState>, mut shutdown_rx: watch::Receiver<bool>) {
    let client = ReadOnlyBridgeClient::new(state.bridge_target, state.io_timeout);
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
                    // Either unpaused or manual refresh triggered — do one full poll immediately.
                    do_poll_once(&state, &client, &codec, true).await;
                }
            }
            continue;
        }

        let full = tick_idx == 0 || tick_idx % FULL_REFRESH_EVERY == 0;
        let ok = do_poll_once(&state, &client, &codec, full).await;
        let sleep_dur = if ok {
            tick_idx = tick_idx.wrapping_add(1);
            Duration::from_millis(interval_ms.clamp(300, 60_000))
        } else {
            // Keep tick_idx at 0 so the first poll after laser power-on fetches all 18 registers,
            // and back off so an idle/powered-off laser does not flood the single-session bridge.
            tick_idx = 0;
            state.offline_interval
        };
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() { break; }
            }
            _ = state.refresh_notify.notified() => {
                // Reset to full refresh on manual refresh or resume.
                tick_idx = 0;
            }
            _ = tokio::time::sleep(sleep_dur) => {}
        }
    }
}

async fn do_poll_once(
    state: &Arc<AppState>,
    client: &ReadOnlyBridgeClient,
    codec: &SwizzleCodec,
    full_refresh: bool,
) -> bool {
    // Yield immediately whenever a LightBurn Desktop client owns the proxy/bridge session.
    let Some(_poller_guard) = state.gate.try_acquire_poller() else {
        debug!("skipping read-only poll tick while LightBurn Desktop client is active");
        return true;
    };
    // Run a zero-laser 'P' probe on initial connect or whenever the laser was previously offline
    // so `lbb_bridge_reachable` stays accurate even when the laser cutter is switched off.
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
                        format!(
                            "Bridge probe OK: v{ver} ({:.2} ms)",
                            report.rtt_ms
                        ),
                    );
                }
            }
            Err(e) => {
                record_error(state, format!("Bridge probe failed: {e}"), false).await;
                return false;
            }
        }
    }

    let regs = if full_refresh {
        ReadOnlyRegister::DEFAULT_INSPECT_SET
    } else {
        FAST_LIVE_REGISTERS
    };

    debug!(
        full_refresh,
        count = regs.len(),
        "polling read-only Ruida registers"
    );

    match client.query_registers(codec, regs).await {
        Ok(outcomes) => {
            let (snapshot_clone, loki_events, prom_push_body) = {
                let mut snap = state.snapshot.write().await;
                let was_connected = snap.connection_status == ConnectionStatus::Connected;
                let mut events = snap.apply_outcomes(&outcomes);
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
                (snap.clone(), events, prom)
            };
            let _ = state.ws_tx.send(WsMessage::Snapshot(snapshot_clone));

            // Emit structured tracing logs (picked up automatically by Grafana Alloy on k3s)
            // and optionally push directly to Loki / VictoriaMetrics for off-cluster hosts.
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
            true
        }
        Err(e) => {
            record_error(state, format!("Read-only poll error: {e}"), true).await;
            false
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
