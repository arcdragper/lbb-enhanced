//! Async cross-platform LightBurn Bridge relay server (`TCP :5005` ↔ `UDP :50200 / :40200`).
//!
//! Implements the exact wire contract documented in `docs/protocol/bridge-relay-protocol.md`,
//! enhanced with:
//! - Configurable [`SafetyMode`] (`ReadOnly` by default so non-read opcodes cannot reach UDP).
//! - Clean parser reset after `'P'` pings.
//! - Structured [`BridgeEvent`] broadcast channel for telemetry and live UI.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bytes::Bytes;
use lbb_proto::{
    read_frame, should_forward_reply_to_tcp, write_frame, BridgeFrame, BridgeProtoError,
    BridgeVersion, FrameType,
};
use ruida_proto::{classify_unswizzled_command, CommandSafety, JobStreamParser, SwizzleCodec};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{broadcast, watch};
use tracing::{debug, info, warn};

use crate::config::{BridgeConfig, SafetyMode};
use crate::events::BridgeEvent;
use crate::proxy::{emit_dpi_event, SessionGate};

pub struct BridgeServer {
    config: BridgeConfig,
    events_tx: broadcast::Sender<BridgeEvent>,
    gate: Arc<SessionGate>,
}

impl BridgeServer {
    pub fn new(config: BridgeConfig) -> Self {
        let (events_tx, _) = broadcast::channel(256);
        Self {
            config,
            events_tx,
            gate: SessionGate::new(),
        }
    }

    pub fn with_shared(
        config: BridgeConfig,
        events_tx: broadcast::Sender<BridgeEvent>,
        gate: Arc<SessionGate>,
    ) -> Self {
        Self {
            config,
            events_tx,
            gate,
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<BridgeEvent> {
        self.events_tx.subscribe()
    }

    /// Bind the TCP listener and serve sessions sequentially until `shutdown_rx` signals `true`.
    ///
    /// Returns the bound local TCP address via `bound_tx` (useful when binding `:0` in tests).
    pub async fn run(
        self,
        mut shutdown_rx: watch::Receiver<bool>,
        bound_tx: Option<tokio::sync::oneshot::Sender<SocketAddr>>,
    ) -> Result<()> {
        let listener = TcpListener::bind(self.config.listen_addr)
            .await
            .with_context(|| format!("failed to bind TCP listener on {}", self.config.listen_addr))?;
        let local_addr = listener.local_addr()?;
        if let Some(tx) = bound_tx {
            let _ = tx.send(local_addr);
        }

        info!(
            listen = %local_addr,
            laser = %self.config.laser_tx_addr(),
            rx_bind = %self.config.local_rx_bind_addr(),
            safety_mode = ?self.config.safety_mode,
            "lbb-enhanced bridge server listening"
        );

        loop {
            if *shutdown_rx.borrow() {
                info!("bridge server shutting down");
                break;
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        info!("bridge server shutting down");
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    let (stream, peer) = match accept_res {
                        Ok(pair) => pair,
                        Err(e) => {
                            warn!(error = %e, "TCP accept error");
                            continue;
                        }
                    };
                    let _ = self.events_tx.send(BridgeEvent::ClientConnected { peer });
                    let reason = match self.handle_session(stream, peer, &mut shutdown_rx).await {
                        Ok(r) => r,
                        Err(e) => format!("error: {e}"),
                    };
                    info!(%peer, %reason, "client session ended");
                    let _ = self.events_tx.send(BridgeEvent::ClientDisconnected { peer, reason });
                }
            }
        }
        Ok(())
    }

    async fn handle_session(
        &self,
        mut tcp: TcpStream,
        peer: SocketAddr,
        shutdown_rx: &mut watch::Receiver<bool>,
    ) -> Result<String> {
        let _ = tcp.set_nodelay(true);
        let _gate_guard = self.gate.acquire_client().await;
        info!(%peer, safety_mode = ?self.config.safety_mode, "accepted bridge client");

        let codec = SwizzleCodec::new(self.config.ruida_magic);
        let mut dpi = JobStreamParser::new();

        // Lazily bind UDP sockets only if/when an `'L'` laser frame arrives so `'P'` probes
        // never touch UDP `:40200` or the laser!
        let mut udp_sockets: Option<(UdpSocket, UdpSocket)> = None;
        let mut learned_ack: Option<u8> = None;
        let mut got_ack = true;
        let mut last_tx_len: usize = 0;
        let mut last_tx_time = Instant::now();
        let mut udp_buf = [0u8; 2048];

        loop {
            if !got_ack && last_tx_time.elapsed() > self.config.ack_timeout() {
                let waited = last_tx_time.elapsed();
                warn!(%peer, ?waited, "laser ACK timeout");
                let _ = self.events_tx.send(BridgeEvent::LaserTimeout { waited });
                return Ok("laser timeout".to_string());
            }

            // Build an optional future for reading TCP only when `got_ack == true`
            // (stop-and-wait lockstep matching the reference LightBurn Bridge).
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        return Ok("server shutdown".to_string());
                    }
                }

                frame_res = read_frame(&mut tcp), if got_ack => {
                    let frame = match frame_res {
                        Ok(f) => f,
                        Err(BridgeProtoError::Eof) => {
                            for evt in dpi.finish_session(false) {
                                emit_dpi_event(&self.events_tx, evt);
                            }
                            return Ok("client closed".to_string());
                        }
                        Err(e) => {
                            for evt in dpi.finish_session(true) {
                                emit_dpi_event(&self.events_tx, evt);
                            }
                            return Err(e.into());
                        }
                    };

                    match frame.frame_type {
                        FrameType::Ping => {
                            let resp = BridgeFrame::ping_response(BridgeVersion::V1_0);
                            write_frame(&mut tcp, &resp).await?;
                            debug!(%peer, version = %BridgeVersion::V1_0, "replied to 'P' probe");
                            let _ = self.events_tx.send(BridgeEvent::PingResponded {
                                peer,
                                version: BridgeVersion::V1_0.to_string(),
                            });
                        }
                        FrameType::Laser => {
                            // Inspect/classify payload before sending to UDP!
                            let decoded_opt = codec.decode_udp_packet(&frame.payload).ok();
                            let first_byte = decoded_opt.as_ref().and_then(|d| d.first().copied());
                            let safety = decoded_opt
                                .as_deref()
                                .map(classify_unswizzled_command)
                                .unwrap_or(CommandSafety::WriteOrHazardous);

                            if self.config.safety_mode == SafetyMode::ReadOnly
                                && safety != CommandSafety::ReadOnly
                            {
                                warn!(
                                    %peer,
                                    len = frame.payload.len(),
                                    ?safety,
                                    first_byte = ?first_byte.map(|b| format!("0x{b:02X}")),
                                    "BLOCKED non-read-only Ruida command in ReadOnly safety mode"
                                );
                                let _ = self.events_tx.send(BridgeEvent::CommandBlockedBySafetyMode {
                                    peer,
                                    payload_len: frame.payload.len(),
                                    safety,
                                    first_unswizzled_byte: first_byte,
                                });
                                for evt in dpi.finish_session(true) {
                                    emit_dpi_event(&self.events_tx, evt);
                                }
                                return Ok("blocked non-read-only command in ReadOnly mode".to_string());
                            }

                            // Bind UDP sockets on first permitted `'L'` frame.
                            if udp_sockets.is_none() {
                                let out_sock = UdpSocket::bind(self.config.local_tx_bind_addr())
                                    .await
                                    .context("failed to bind outbound UDP socket")?;
                                let in_sock = UdpSocket::bind(self.config.local_rx_bind_addr())
                                    .await
                                    .with_context(|| {
                                        format!(
                                            "failed to bind Ruida reply UDP socket on {}",
                                            self.config.local_rx_bind_addr()
                                        )
                                    })?;
                                udp_sockets = Some((out_sock, in_sock));
                            }

                            let (out_sock, _) = udp_sockets.as_ref().unwrap();
                            out_sock.send_to(&frame.payload, self.config.laser_tx_addr()).await?;

                            last_tx_len = frame.payload.len();
                            last_tx_time = Instant::now();
                            got_ack = false;

                            let _ = self.events_tx.send(BridgeEvent::LaserPacketSent {
                                payload_len: last_tx_len,
                                safety,
                            });

                            if let Some(unswizzled) = decoded_opt {
                                for evt in dpi.feed_unswizzled(&unswizzled) {
                                    emit_dpi_event(&self.events_tx, evt);
                                }
                            }
                        }
                        FrameType::Unknown(b) => {
                            warn!(%peer, frame_type = format_args!("0x{b:02X}"), "unhandled bridge frame type");
                        }
                    }
                }

                udp_res = async {
                    let (_, in_sock) = udp_sockets.as_ref().unwrap();
                    in_sock.recv_from(&mut udp_buf).await
                }, if udp_sockets.is_some() => {
                    let (n, _src) = udp_res?;
                    let data = &udp_buf[..n];
                    let rtt_ms = last_tx_time.elapsed().as_secs_f64() * 1000.0;

                    let forward = should_forward_reply_to_tcp(n, last_tx_len);
                    if forward {
                        let reply = BridgeFrame::laser(Bytes::copy_from_slice(data))?;
                        write_frame(&mut tcp, &reply).await?;
                    }

                    let _ = self.events_tx.send(BridgeEvent::LaserReplyReceived {
                        reply_len: n,
                        forwarded_to_tcp: forward,
                        rtt_ms,
                    });

                    if n == 1 {
                        let byte = data[0];
                        match learned_ack {
                            None => {
                                learned_ack = Some(byte);
                                got_ack = true;
                            }
                            Some(expected) if expected != byte => {
                                warn!(
                                    %peer,
                                    expected = format_args!("0x{expected:02X}"),
                                    actual = format_args!("0x{byte:02X}"),
                                    "non-ACK byte received from Ruida controller; closing session"
                                );
                                let _ = self.events_tx.send(BridgeEvent::NonAckReceived {
                                    expected,
                                    actual: byte,
                                });
                                return Ok(format!("non-ack 0x{byte:02X}"));
                            }
                            Some(_) => {
                                got_ack = true;
                            }
                        }
                    }
                }

                _ = tokio::time::sleep(Duration::from_millis(250)), if !got_ack => {
                    // Periodic wakeup so the timeout check at loop top fires promptly.
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ReadOnlyBridgeClient;
    use lbb_sim::{MockRuidaController, SimState};
    use ruida_proto::{ReadOnlyRegister, RegisterValue};
    use std::net::{IpAddr, Ipv4Addr};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn end_to_end_ping_and_read_only_inspect_against_sim() {
        // Reserve a free UDP reply port for the bridge by binding ephemerally, then releasing.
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

        let cfg = BridgeConfig {
            listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            laser_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            laser_tx_port: sim.rx_addr().port(),
            laser_rx_port: rx_port,
            local_udp_bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            safety_mode: SafetyMode::ReadOnly,
            ..Default::default()
        };

        let server = BridgeServer::new(cfg);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (bound_tx, bound_rx) = tokio::sync::oneshot::channel();
        let srv_handle = tokio::spawn(server.run(shutdown_rx, Some(bound_tx)));
        let bridge_addr = bound_rx.await.unwrap();

        let client = ReadOnlyBridgeClient::new(bridge_addr, Duration::from_secs(3));

        // 1. Ping probe ('P')
        let probe = client.probe().await.unwrap();
        assert_eq!(probe.version, BridgeVersion::V1_0);

        // 2. Read-only telemetry inspection against simulated Ruida
        let codec = SwizzleCodec::default();
        let outcomes = client
            .query_registers(&codec, ReadOnlyRegister::DEFAULT_INSPECT_SET)
            .await
            .unwrap();
        assert_eq!(outcomes.len(), ReadOnlyRegister::DEFAULT_INSPECT_SET.len());
        assert_eq!(
            outcomes[0].value,
            Some(RegisterValue::Text("LBB-SIM-RDC6442G".to_string()))
        );
        assert_eq!(outcomes[1].value, Some(RegisterValue::CardId(0x6500_6500)));

        // 3. Verify ReadOnly safety mode BLOCKS a hazardous cut command (0xA8) before UDP!
        let mut raw_tcp = TcpStream::connect(bridge_addr).await.unwrap();
        let hazardous_udp = codec.encode_udp_packet(&[0xA8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        write_frame(&mut raw_tcp, &BridgeFrame::laser(hazardous_udp).unwrap())
            .await
            .unwrap();
        let res = read_frame(&mut raw_tcp).await;
        assert!(
            matches!(res, Err(BridgeProtoError::Eof)),
            "bridge must close session without forwarding hazardous command in ReadOnly mode"
        );

        let _ = shutdown_tx.send(true);
        srv_handle.await.unwrap().unwrap();
        sim.shutdown().await;
    }
}
