//! Strictly read-only direct Ruida UDP client (`UDP :50200` out / `UDP :40200` in).
//!
//! Used when the Ruida controller is wired directly to the local Ethernet LAN/switch
//! (no separate Raspberry Pi LightBurn Bridge required).
//!
//! Safety guarantee:
//! - Only accepts allowlisted [`ReadOnlyRegister`]s wrapped in compile-time-enforced
//!   [`ReadOnlyPacket`] (`0xDA 0x00 <u14>`). Cannot emit motion, write, or laser-fire commands.
//! - Binds UDP `:40200` only for the brief duration of a poll burst (~10–25 ms) and drops
//!   it immediately so [`crate::BridgeServer`] can acquire it cleanly via [`crate::SessionGate`].

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use ruida_proto::{parse_da01_reply, ReadOnlyPacket, ReadOnlyRegister, SwizzleCodec};
use tokio::net::UdpSocket;
use tokio::time::timeout;
use tracing::debug;

use crate::client::{hex_bytes, QueryOutcome};

/// Strictly read-only direct UDP client for talking straight to a Ruida DSP controller.
#[derive(Debug, Clone)]
pub struct DirectRuidaClient {
    laser_tx_addr: SocketAddr,
    local_rx_bind: SocketAddr,
    local_tx_bind: SocketAddr,
    io_timeout: Duration,
}

impl DirectRuidaClient {
    pub fn new(
        laser_ip: IpAddr,
        tx_port: u16,
        rx_port: u16,
        local_bind_ip: IpAddr,
        io_timeout: Duration,
    ) -> Self {
        Self {
            laser_tx_addr: SocketAddr::new(laser_ip, tx_port),
            local_rx_bind: SocketAddr::new(local_bind_ip, rx_port),
            local_tx_bind: SocketAddr::new(local_bind_ip, 0),
            io_timeout,
        }
    }

    pub const fn laser_tx_addr(&self) -> SocketAddr {
        self.laser_tx_addr
    }

    /// Query a batch of strictly allowlisted [`ReadOnlyRegister`]s directly over UDP.
    pub async fn query_registers(
        &self,
        codec: &SwizzleCodec,
        registers: &[ReadOnlyRegister],
    ) -> Result<Vec<QueryOutcome>> {
        let in_sock = UdpSocket::bind(self.local_rx_bind).await.with_context(|| {
            format!(
                "failed to bind direct Ruida reply UDP socket on {}",
                self.local_rx_bind
            )
        })?;
        let out_sock = UdpSocket::bind(self.local_tx_bind)
            .await
            .context("failed to bind outbound direct Ruida UDP socket")?;

        let mut results = Vec::with_capacity(registers.len());
        let mut buf = [0u8; 1024];

        for &reg in registers {
            let pkt = ReadOnlyPacket::read_register(codec, reg);
            debug!(
                register = ?reg,
                target = %self.laser_tx_addr,
                addr = format_args!("0x{:04X}", reg.address()),
                "sending direct UDP read-only Ruida query"
            );

            let start = Instant::now();
            timeout(
                self.io_timeout,
                out_sock.send_to(pkt.udp_wire_bytes(), self.laser_tx_addr),
            )
            .await
            .with_context(|| format!("timed out sending direct UDP query for {reg:?}"))??;

            let mut ack_wire_byte = None;
            let mut reply_payload: Option<Vec<u8>> = None;

            for _ in 0..4 {
                let (n, _src) = timeout(self.io_timeout, in_sock.recv_from(&mut buf))
                    .await
                    .with_context(|| {
                        format!(
                            "timed out waiting for direct Ruida UDP reply to {reg:?} from {}",
                            self.laser_tx_addr
                        )
                    })??;

                let data = &buf[..n];
                if data.len() == 1 {
                    let b = data[0];
                    ack_wire_byte = Some(b);
                    if b == codec.err_wire_byte() || b == codec.checksum_fail_wire_byte() {
                        bail!(
                            "Ruida controller returned error/NAK wire byte 0x{b:02X} for {reg:?}"
                        );
                    }
                } else if !data.is_empty() {
                    reply_payload = Some(data.to_vec());
                    break;
                }
            }

            let rtt_ms = start.elapsed().as_secs_f64() * 1000.0;
            let raw_reply = reply_payload.unwrap_or_default();
            let unswizzled = codec.decode_reply(&raw_reply);
            let (value, parse_error) = match parse_da01_reply(&unswizzled) {
                Ok((_addr, val)) => (Some(val), None),
                Err(e) => (None, Some(e.to_string())),
            };

            results.push(QueryOutcome {
                register: reg,
                address: reg.address(),
                ack_wire_byte,
                ack_matched_expected: ack_wire_byte == Some(codec.ack_wire_byte()),
                raw_reply_hex: hex_bytes(&raw_reply),
                unswizzled_reply_hex: hex_bytes(&unswizzled),
                value,
                parse_error,
                rtt_ms,
            });
        }

        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lbb_sim::{MockRuidaController, SimState};
    use ruida_proto::RegisterValue;
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn direct_udp_client_reads_registers_from_sim() {
        let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let rx_port = probe.local_addr().unwrap().port();
        drop(probe);

        let sim = MockRuidaController::spawn(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), rx_port),
            SimState::default(),
        )
        .await
        .unwrap();

        let client = DirectRuidaClient::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            sim.rx_addr().port(),
            rx_port,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            Duration::from_secs(2),
        );
        let codec = SwizzleCodec::default();
        let out = client
            .query_registers(&codec, ReadOnlyRegister::DEFAULT_INSPECT_SET)
            .await
            .unwrap();
        assert_eq!(out.len(), ReadOnlyRegister::DEFAULT_INSPECT_SET.len());
        assert_eq!(
            out[0].value,
            Some(RegisterValue::Text("LBB-SIM-RDC6442G".to_string()))
        );
        assert!(out.iter().all(|o| o.ack_matched_expected));

        sim.shutdown().await;
    }
}
