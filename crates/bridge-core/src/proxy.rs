//! Transparent LightBurn Bridge TCP proxy (`TCP :5005` -> upstream Bridge `TCP :5005`)
//! with passive `.rd` job Deep Packet Inspection (DPI), `SafetyMode` gating, and
//! automatic idle-poller coordination (`SessionGate`).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use lbb_proto::{
    read_frame, write_frame, BridgeFrame, BridgeProtoError, BridgeVersion, FrameType,
};
use ruida_proto::{
    classify_unswizzled_command, CommandSafety, JobDpiEvent, JobStreamParser, SwizzleCodec,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch, Mutex};
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::config::SafetyMode;
use crate::events::BridgeEvent;

/// Shared exclusive gate between a LightBurn Desktop relay/proxy session and the
/// background read-only telemetry poller so they never contend on TCP `:5005` or UDP `:40200`.
#[derive(Debug, Default)]
pub struct SessionGate {
    lock: Mutex<()>,
    client_active: AtomicBool,
}

impl SessionGate {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Returns `true` while a LightBurn Desktop client is actively connected on `:5005`.
    pub fn is_client_active(&self) -> bool {
        self.client_active.load(Ordering::SeqCst)
    }

    /// Acquire exclusive access for an active LightBurn Desktop client session.
    pub async fn acquire_client(&self) -> ClientGateGuard<'_> {
        self.client_active.store(true, Ordering::SeqCst);
        let guard = self.lock.lock().await;
        ClientGateGuard {
            gate: self,
            _guard: guard,
        }
    }

    /// Try to acquire exclusive access for a short read-only idle poll.
    /// Immediately returns `None` if LightBurn Desktop is connected or waiting.
    pub fn try_acquire_poller(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if self.is_client_active() {
            return None;
        }
        self.lock.try_lock().ok()
    }
}

pub struct ClientGateGuard<'a> {
    gate: &'a SessionGate,
    _guard: tokio::sync::MutexGuard<'a, ()>,
}

impl Drop for ClientGateGuard<'_> {
    fn drop(&mut self) {
        self.gate.client_active.store(false, Ordering::SeqCst);
    }
}

/// Configuration for [`TcpBridgeProxy`].
#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub listen_addr: SocketAddr,
    pub upstream_bridge: SocketAddr,
    pub ruida_magic: u8,
    pub safety_mode: SafetyMode,
    pub connect_timeout: Duration,
}

/// Transparent LightBurn Bridge TCP proxy with passive `.rd` job DPI.
pub struct TcpBridgeProxy {
    config: ProxyConfig,
    events_tx: broadcast::Sender<BridgeEvent>,
    gate: Arc<SessionGate>,
}

impl TcpBridgeProxy {
    pub fn new(
        config: ProxyConfig,
        events_tx: broadcast::Sender<BridgeEvent>,
        gate: Arc<SessionGate>,
    ) -> Self {
        Self {
            config,
            events_tx,
            gate,
        }
    }

    pub async fn run(
        self,
        mut shutdown_rx: watch::Receiver<bool>,
        bound_tx: Option<tokio::sync::oneshot::Sender<SocketAddr>>,
    ) -> Result<()> {
        let listener = TcpListener::bind(self.config.listen_addr)
            .await
            .with_context(|| {
                format!(
                    "failed to bind TCP bridge proxy on {}",
                    self.config.listen_addr
                )
            })?;
        let local_addr = listener.local_addr()?;
        if let Some(tx) = bound_tx {
            let _ = tx.send(local_addr);
        }

        info!(
            listen = %local_addr,
            upstream = %self.config.upstream_bridge,
            safety_mode = ?self.config.safety_mode,
            "lbb-enhanced transparent LightBurn Bridge TCP proxy listening"
        );

        loop {
            if *shutdown_rx.borrow() {
                info!("TCP bridge proxy shutting down");
                break;
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        info!("TCP bridge proxy shutting down");
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    let (client_tcp, peer) = match accept_res {
                        Ok(pair) => pair,
                        Err(e) => {
                            warn!(error = %e, "TCP proxy accept error");
                            continue;
                        }
                    };
                    let _ = self.events_tx.send(BridgeEvent::ClientConnected { peer });
                    let reason = match self.handle_client(client_tcp, peer, &mut shutdown_rx).await {
                        Ok(r) => r,
                        Err(e) => format!("error: {e}"),
                    };
                    info!(%peer, %reason, "proxy client session ended");
                    let _ = self.events_tx.send(BridgeEvent::ClientDisconnected { peer, reason });
                }
            }
        }
        Ok(())
    }

    async fn handle_client(
        &self,
        mut client_tcp: TcpStream,
        peer: SocketAddr,
        shutdown_rx: &mut watch::Receiver<bool>,
    ) -> Result<String> {
        let _ = client_tcp.set_nodelay(true);
        // Pause idle telemetry poller for the duration of this LightBurn Desktop session.
        let _gate_guard = self.gate.acquire_client().await;
        info!(%peer, upstream = %self.config.upstream_bridge, safety_mode = ?self.config.safety_mode, "accepted LightBurn proxy session (idle poller yielded)");

        let codec = SwizzleCodec::new(self.config.ruida_magic);
        let mut dpi = JobStreamParser::new();
        let mut upstream_opt: Option<TcpStream> = None;
        let mut aborted = false;

        let reason = loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        aborted = true;
                        break "proxy shutdown".to_string();
                    }
                }

                client_frame = read_frame(&mut client_tcp) => {
                    let frame = match client_frame {
                        Ok(f) => f,
                        Err(BridgeProtoError::Eof) => break "client closed".to_string(),
                        Err(e) => {
                            aborted = true;
                            break format!("client read error: {e}");
                        }
                    };

                    match frame.frame_type {
                        FrameType::Ping => {
                            // Answer 'P' probes directly so LightBurn discovery never touches
                            // the upstream bridge unnecessarily (and works even if upstream is busy).
                            let resp = BridgeFrame::ping_response(BridgeVersion::V1_0);
                            write_frame(&mut client_tcp, &resp).await?;
                            debug!(%peer, "proxy answered 'P' discovery probe locally");
                            let _ = self.events_tx.send(BridgeEvent::PingResponded {
                                peer,
                                version: BridgeVersion::V1_0.to_string(),
                            });
                        }
                        FrameType::Laser => {
                            let decoded_opt = codec.decode_udp_packet(&frame.payload).ok();
                            let safety = decoded_opt
                                .as_deref()
                                .map(classify_unswizzled_command)
                                .unwrap_or(CommandSafety::WriteOrHazardous);

                            if self.config.safety_mode == SafetyMode::ReadOnly
                                && safety != CommandSafety::ReadOnly
                            {
                                let first_byte = decoded_opt.as_ref().and_then(|d| d.first().copied());
                                warn!(
                                    %peer,
                                    len = frame.payload.len(),
                                    ?safety,
                                    first_byte = ?first_byte.map(|b| format!("0x{b:02X}")),
                                    "BLOCKED non-read-only command in ReadOnly proxy mode"
                                );
                                let _ = self.events_tx.send(BridgeEvent::CommandBlockedBySafetyMode {
                                    peer,
                                    payload_len: frame.payload.len(),
                                    safety,
                                    first_unswizzled_byte: first_byte,
                                });
                                aborted = true;
                                break "blocked non-read-only command in ReadOnly mode".to_string();
                            }

                            // Lazily open upstream TCP :5005 connection on first permitted 'L' frame.
                            if upstream_opt.is_none() {
                                let up = timeout(
                                    self.config.connect_timeout,
                                    TcpStream::connect(self.config.upstream_bridge),
                                )
                                .await
                                .with_context(|| {
                                    format!(
                                        "timed out connecting to upstream bridge {}",
                                        self.config.upstream_bridge
                                    )
                                })??;
                                let _ = up.set_nodelay(true);
                                upstream_opt = Some(up);
                            }

                            // Forward frame verbatim to upstream bridge!
                            let up = upstream_opt.as_mut().unwrap();
                            write_frame(up, &frame).await?;
                            let _ = self.events_tx.send(BridgeEvent::LaserPacketSent {
                                payload_len: frame.payload.len(),
                                safety,
                            });

                            // Passive DPI off the forwarding critical path.
                            if let Some(unswizzled) = decoded_opt {
                                for dpi_evt in dpi.feed_unswizzled(&unswizzled) {
                                    emit_dpi_event(&self.events_tx, dpi_evt);
                                }
                            }
                        }
                        FrameType::Unknown(b) => {
                            warn!(%peer, frame_type = format_args!("0x{b:02X}"), "proxy ignored unknown frame type");
                        }
                    }
                }

                up_frame = async {
                    let up = upstream_opt.as_mut().unwrap();
                    read_frame(up).await
                }, if upstream_opt.is_some() => {
                    match up_frame {
                        Ok(frame) => {
                            let reply_len = frame.payload.len();
                            write_frame(&mut client_tcp, &frame).await?;
                            let _ = self.events_tx.send(BridgeEvent::LaserReplyReceived {
                                reply_len,
                                forwarded_to_tcp: true,
                                rtt_ms: 0.0,
                            });
                        }
                        Err(BridgeProtoError::Eof) => {
                            break "upstream bridge closed".to_string();
                        }
                        Err(e) => {
                            aborted = true;
                            break format!("upstream read error: {e}");
                        }
                    }
                }
            }
        };

        for dpi_evt in dpi.finish_session(aborted) {
            emit_dpi_event(&self.events_tx, dpi_evt);
        }

        Ok(reason)
    }
}

pub(crate) fn emit_dpi_event(tx: &broadcast::Sender<BridgeEvent>, evt: JobDpiEvent) {
    match evt {
        JobDpiEvent::Started(job) => {
            let _ = tx.send(BridgeEvent::JobStarted { job });
        }
        JobDpiEvent::Updated(job) => {
            let _ = tx.send(BridgeEvent::JobUpdated { job });
        }
        JobDpiEvent::Finished(job) => {
            let _ = tx.send(BridgeEvent::JobFinished { job });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BridgeConfig;
    use crate::server::BridgeServer;
    use lbb_sim::{MockRuidaController, SimState};
    use ruida_proto::{encode_u14, encode_u35, JobStatus};
    use std::net::{IpAddr, Ipv4Addr};

    #[tokio::test]
    async fn proxy_transparently_relays_and_extracts_rd_job_preview() {
        let probe_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let rx_port = probe_sock.local_addr().unwrap().port();
        drop(probe_sock);

        let sim = MockRuidaController::spawn(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), rx_port),
            SimState::default(),
        )
        .await
        .unwrap();

        // Upstream bridge (simulating the official Pi Bridge in passthrough mode)
        let upstream_srv = BridgeServer::new(BridgeConfig {
            listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            laser_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            laser_tx_port: sim.rx_addr().port(),
            laser_rx_port: rx_port,
            local_udp_bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            safety_mode: SafetyMode::Passthrough,
            ..Default::default()
        });
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (up_tx, up_rx) = tokio::sync::oneshot::channel();
        let up_handle = tokio::spawn(upstream_srv.run(shutdown_rx.clone(), Some(up_tx)));
        let upstream_addr = up_rx.await.unwrap();

        // Transparent TCP proxy in front of upstream bridge
        let (events_tx, mut events_rx) = broadcast::channel(64);
        let gate = SessionGate::new();
        let proxy = TcpBridgeProxy::new(
            ProxyConfig {
                listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
                upstream_bridge: upstream_addr,
                ruida_magic: 0x88,
                safety_mode: SafetyMode::Passthrough,
                connect_timeout: Duration::from_secs(3),
            },
            events_tx,
            gate,
        );
        let (px_tx, px_rx) = tokio::sync::oneshot::channel();
        let px_handle = tokio::spawn(proxy.run(shutdown_rx, Some(px_tx)));
        let proxy_addr = px_rx.await.unwrap();

        // Connect as synthetic LightBurn Desktop client
        let mut client = TcpStream::connect(proxy_addr).await.unwrap();
        let codec = SwizzleCodec::default();

        // Build synthetic square .rd job
        let mut rd = Vec::new();
        rd.extend_from_slice(&[0xE7, 0x01]);
        rd.extend_from_slice(b"square-test\0");
        rd.extend_from_slice(&[0xC9, 0x04, 0x00]);
        rd.extend_from_slice(&encode_u35(30_000));
        rd.extend_from_slice(&[0xC6, 0x32, 0x00]);
        rd.extend_from_slice(&encode_u14((50.0 * 163.84) as u16));
        rd.push(0x88);
        rd.extend_from_slice(&encode_u35(50_000));
        rd.extend_from_slice(&encode_u35(50_000));
        for (x, y) in [(150_000, 50_000), (150_000, 150_000), (50_000, 150_000), (50_000, 50_000)] {
            rd.push(0xA8);
            rd.extend_from_slice(&encode_u35(x));
            rd.extend_from_slice(&encode_u35(y));
        }
        rd.push(0xD7);

        let udp_pkt = codec.encode_udp_packet(&rd);
        write_frame(&mut client, &BridgeFrame::laser(udp_pkt).unwrap())
            .await
            .unwrap();
        // Expect 1-byte ACK forwarded back (since payload <= 500 bytes)
        let ack = read_frame(&mut client).await.unwrap();
        assert_eq!(&ack.payload[..], &[0xC6]);
        drop(client);

        // Drain events until JobFinished arrives
        let mut finished_job = None;
        for _ in 0..16 {
            if let Ok(Ok(evt)) = timeout(Duration::from_secs(2), events_rx.recv()).await {
                if let BridgeEvent::JobFinished { job } = evt {
                    finished_job = Some(job);
                    break;
                }
            }
        }

        let job = finished_job.expect("proxy should emit JobFinished via passive DPI");
        assert_eq!(job.name, "square-test");
        assert_eq!(job.status, JobStatus::Completed);
        assert_eq!(job.cut_segment_count, 4);
        assert!((job.cut_distance_mm - 400.0).abs() < 0.1);

        let _ = shutdown_tx.send(true);
        px_handle.await.unwrap().unwrap();
        up_handle.await.unwrap().unwrap();
        sim.shutdown().await;
    }
}
