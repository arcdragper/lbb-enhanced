//! Strictly read-only client for probing a LightBurn Bridge (`'P'`) and querying
//! allowlisted Ruida telemetry registers (`0xDA 0x00`) through a bridge.
//!
//! Safety guarantee:
//! - [`ReadOnlyBridgeClient::probe`] ONLY sends a `'P'` ping frame over TCP `:5005`
//!   and never causes the bridge to transmit any UDP packet to the laser.
//! - [`ReadOnlyBridgeClient::query_register`] ONLY constructs and sends a type-enforced
//!   [`ruida_proto::ReadOnlyPacket`] (`0xDA 0x00 <u14>`).

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use lbb_proto::{read_frame, write_frame, BridgeFrame, BridgeVersion, FrameType};
use ruida_proto::{
    parse_da01_reply, ReadOnlyPacket, ReadOnlyRegister, RegisterValue, SwizzleCodec,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tracing::debug;

/// Result of a `'P'` bridge ping probe (zero laser traffic).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeProbeReport {
    pub target: SocketAddr,
    pub version: BridgeVersion,
    pub rtt_ms: f64,
}

/// Result of querying a single strictly read-only Ruida register through a bridge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryOutcome {
    pub register: ReadOnlyRegister,
    pub address: u16,
    pub ack_wire_byte: Option<u8>,
    pub ack_matched_expected: bool,
    pub raw_reply_hex: String,
    pub unswizzled_reply_hex: String,
    pub value: Option<RegisterValue>,
    pub parse_error: Option<String>,
    pub rtt_ms: f64,
}

/// Strictly read-only TCP client for talking to an official or `lbb-enhanced` LightBurn Bridge.
pub struct ReadOnlyBridgeClient {
    target: SocketAddr,
    io_timeout: Duration,
}

impl ReadOnlyBridgeClient {
    pub fn new(target: SocketAddr, io_timeout: Duration) -> Self {
        Self { target, io_timeout }
    }

    /// Perform a `'P'` bridge ping/discovery probe.
    ///
    /// Opens a fresh TCP connection, sends `P\x00\x01\x00`, reads the 5-byte
    /// `P\x00\x02<major><minor>` reply, and closes the connection cleanly.
    /// Does **not** send any bytes to the Ruida laser controller.
    pub async fn probe(&self) -> Result<BridgeProbeReport> {
        let start = Instant::now();
        let mut stream = timeout(self.io_timeout, TcpStream::connect(self.target))
            .await
            .with_context(|| format!("timed out connecting to bridge at {}", self.target))?
            .with_context(|| format!("failed to connect to bridge at {}", self.target))?;
        let _ = stream.set_nodelay(true);

        let req = BridgeFrame::ping_request();
        timeout(self.io_timeout, write_frame(&mut stream, &req))
            .await
            .context("timed out sending 'P' ping request")??;

        let resp = timeout(self.io_timeout, read_frame(&mut stream))
            .await
            .context("timed out waiting for 'P' ping response")??;

        let version = resp.parse_ping_version()?;
        let rtt_ms = start.elapsed().as_secs_f64() * 1000.0;

        Ok(BridgeProbeReport {
            target: self.target,
            version,
            rtt_ms,
        })
    }

    /// Query a single allowlisted [`ReadOnlyRegister`] over a fresh or existing session.
    ///
    /// Opens a dedicated TCP session per batch via [`Self::query_registers`] so the official
    /// bridge learns the 1-byte ACK cleanly once and closes cleanly afterward.
    pub async fn query_registers(
        &self,
        codec: &SwizzleCodec,
        registers: &[ReadOnlyRegister],
    ) -> Result<Vec<QueryOutcome>> {
        let mut stream = timeout(self.io_timeout, TcpStream::connect(self.target))
            .await
            .with_context(|| format!("timed out connecting to bridge at {}", self.target))?
            .with_context(|| format!("failed to connect to bridge at {}", self.target))?;
        let _ = stream.set_nodelay(true);

        let mut results = Vec::with_capacity(registers.len());
        for &reg in registers {
            let outcome = self.query_one_on_stream(&mut stream, codec, reg).await?;
            results.push(outcome);
        }
        Ok(results)
    }

    async fn query_one_on_stream(
        &self,
        stream: &mut TcpStream,
        codec: &SwizzleCodec,
        reg: ReadOnlyRegister,
    ) -> Result<QueryOutcome> {
        // Type-enforced read-only packet: impossible to emit non-read opcodes.
        let pkt = ReadOnlyPacket::read_register(codec, reg);
        let frame = BridgeFrame::laser(pkt.udp_wire_bytes().to_vec())?;

        debug!(
            register = ?reg,
            addr = format_args!("0x{:04X}", reg.address()),
            unswizzled = %hex_bytes(pkt.unswizzled()),
            wire = %hex_bytes(pkt.udp_wire_bytes()),
            "sending read-only Ruida register query"
        );

        let start = Instant::now();
        timeout(self.io_timeout, write_frame(stream, &frame))
            .await
            .with_context(|| format!("timed out writing query for {reg:?}"))??;

        // Read frames until we receive the multi-byte 0xDA 0x01 reply.
        // Normally Ruida sends: (1) 1-byte ACK (0xC6), then (2) multi-byte reply.
        let mut ack_wire_byte = None;
        let mut reply_payload: Option<Vec<u8>> = None;

        for _ in 0..4 {
            let incoming = timeout(self.io_timeout, read_frame(stream))
                .await
                .with_context(|| format!("timed out waiting for Ruida reply to {reg:?}"))??;

            if incoming.frame_type != FrameType::Laser {
                bail!(
                    "expected 'L' reply frame for {reg:?}, got {:?}",
                    incoming.frame_type
                );
            }

            if incoming.payload.len() == 1 {
                let b = incoming.payload[0];
                ack_wire_byte = Some(b);
                if b == codec.err_wire_byte() || b == codec.checksum_fail_wire_byte() {
                    bail!(
                        "Ruida controller returned error/NAK wire byte 0x{b:02X} for {reg:?}"
                    );
                }
            } else if !incoming.payload.is_empty() {
                reply_payload = Some(incoming.payload.to_vec());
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

        let ack_matched_expected = ack_wire_byte == Some(codec.ack_wire_byte());

        Ok(QueryOutcome {
            register: reg,
            address: reg.address(),
            ack_wire_byte,
            ack_matched_expected,
            raw_reply_hex: hex_bytes(&raw_reply),
            unswizzled_reply_hex: hex_bytes(&unswizzled),
            value,
            parse_error,
            rtt_ms,
        })
    }
}

pub fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
