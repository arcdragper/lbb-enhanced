//! Clean-room implementation of the LightBurn Bridge TCP wire protocol (`TCP :5005`).
//!
//! See `docs/protocol/bridge-relay-protocol.md` for the complete specification.

use std::time::Duration;

use bytes::{BufMut, Bytes, BytesMut};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Default TCP port listened on by LightBurn Bridge relays.
pub const DEFAULT_BRIDGE_PORT: u16 = 5005;

/// Default UDP port on the Ruida controller for outbound command/job datagrams.
pub const DEFAULT_LASER_TX_PORT: u16 = 50200;

/// Default local UDP port where Ruida controllers send all reply datagrams.
pub const DEFAULT_LASER_RX_PORT: u16 = 40200;

/// Payload size threshold above which 1-byte Ruida ACKs are suppressed over TCP.
///
/// Matches the official bridge rule: forward to TCP iff `reply.len() > 1 || last_tx_len <= 500`.
pub const ACK_SUPPRESSION_THRESHOLD: usize = 500;

/// Default Ruida ACK wait timeout (6 seconds in the reference relay).
pub const DEFAULT_LASER_TIMEOUT: Duration = Duration::from_secs(6);

/// Maximum payload length representable in the 16-bit big-endian TCP length field.
pub const MAX_FRAME_PAYLOAD_LEN: usize = u16::MAX as usize;

#[derive(Debug, Error)]
pub enum BridgeProtoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("connection closed cleanly (EOF)")]
    Eof,

    #[error("frame payload length {0} exceeds u16::MAX")]
    PayloadTooLarge(usize),

    #[error("invalid ping version reply: expected 2 bytes, got {0} bytes")]
    InvalidPingReply(usize),

    #[error("unexpected frame type: expected {expected:?}, got {actual:?}")]
    UnexpectedFrameType {
        expected: FrameType,
        actual: FrameType,
    },
}

/// 1-byte ASCII frame type prefix in LightBurn Bridge TCP frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameType {
    /// `0x4C` (`'L'`) — Raw Ruida UDP datagram relay.
    Laser,
    /// `0x50` (`'P'`) — Discovery ping / relay protocol version probe.
    Ping,
    /// Any unrecognized type byte.
    Unknown(u8),
}

impl FrameType {
    pub const fn from_byte(b: u8) -> Self {
        match b {
            b'L' => Self::Laser,
            b'P' => Self::Ping,
            other => Self::Unknown(other),
        }
    }

    pub const fn to_byte(self) -> u8 {
        match self {
            Self::Laser => b'L',
            Self::Ping => b'P',
            Self::Unknown(b) => b,
        }
    }
}

/// Relay protocol version reported in `'P'` ping responses (reference `RuidaRelay` reports `1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeVersion {
    pub major: u8,
    pub minor: u8,
}

impl BridgeVersion {
    pub const V1_0: Self = Self { major: 1, minor: 0 };

    pub const fn to_bytes(self) -> [u8; 2] {
        [self.major, self.minor]
    }
}

impl std::fmt::Display for BridgeVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// A framed LightBurn Bridge TCP message: `[type: u8][len: u16 BE][payload: len bytes]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeFrame {
    pub frame_type: FrameType,
    pub payload: Bytes,
}

impl BridgeFrame {
    pub fn laser(payload: impl Into<Bytes>) -> Result<Self, BridgeProtoError> {
        let payload = payload.into();
        if payload.len() > MAX_FRAME_PAYLOAD_LEN {
            return Err(BridgeProtoError::PayloadTooLarge(payload.len()));
        }
        Ok(Self {
            frame_type: FrameType::Laser,
            payload,
        })
    }

    /// Standard `'P'` discovery/ping probe frame (`P\x00\x01\x00`).
    ///
    /// Note: The reference relay requires `Length >= 1` for `'P'` packets.
    pub fn ping_request() -> Self {
        Self {
            frame_type: FrameType::Ping,
            payload: Bytes::from_static(&[0x00]),
        }
    }

    /// Standard 5-byte `'P'` version response frame (`P\x00\x02<major><minor>`).
    pub fn ping_response(version: BridgeVersion) -> Self {
        Self {
            frame_type: FrameType::Ping,
            payload: Bytes::copy_from_slice(&version.to_bytes()),
        }
    }

    /// Parse a [`BridgeVersion`] out of a `'P'` response frame.
    pub fn parse_ping_version(&self) -> Result<BridgeVersion, BridgeProtoError> {
        if self.frame_type != FrameType::Ping {
            return Err(BridgeProtoError::UnexpectedFrameType {
                expected: FrameType::Ping,
                actual: self.frame_type,
            });
        }
        if self.payload.len() != 2 {
            return Err(BridgeProtoError::InvalidPingReply(self.payload.len()));
        }
        Ok(BridgeVersion {
            major: self.payload[0],
            minor: self.payload[1],
        })
    }

    /// Serialize this frame into wire bytes `[type, len_hi, len_lo, payload...]`.
    pub fn encode(&self) -> Result<Bytes, BridgeProtoError> {
        if self.payload.len() > MAX_FRAME_PAYLOAD_LEN {
            return Err(BridgeProtoError::PayloadTooLarge(self.payload.len()));
        }
        let mut buf = BytesMut::with_capacity(3 + self.payload.len());
        buf.put_u8(self.frame_type.to_byte());
        buf.put_u16(self.payload.len() as u16);
        buf.put_slice(&self.payload);
        Ok(buf.freeze())
    }
}

/// Read a single [`BridgeFrame`] from an async TCP reader.
///
/// Returns `Err(BridgeProtoError::Eof)` when the peer closes cleanly on a frame boundary.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<BridgeFrame, BridgeProtoError> {
    let mut header = [0u8; 3];
    // Distinguish clean EOF before the first header byte from truncated mid-frame EOF.
    let first = match reader.read_u8().await {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(BridgeProtoError::Eof);
        }
        Err(e) => return Err(BridgeProtoError::Io(e)),
    };
    header[0] = first;
    reader.read_exact(&mut header[1..]).await?;

    let frame_type = FrameType::from_byte(header[0]);
    let len = u16::from_be_bytes([header[1], header[2]]) as usize;
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload).await?;
    }
    Ok(BridgeFrame {
        frame_type,
        payload: Bytes::from(payload),
    })
}

/// Write a [`BridgeFrame`] in a single coalesced write + flush.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &BridgeFrame,
) -> Result<(), BridgeProtoError> {
    let encoded = frame.encode()?;
    writer.write_all(&encoded).await?;
    writer.flush().await?;
    Ok(())
}

/// Helper matching the official bridge ACK suppression rule:
/// forward a Ruida UDP reply back over TCP iff `reply_len > 1 || last_tx_len <= 500`.
#[inline]
pub const fn should_forward_reply_to_tcp(reply_len: usize, last_tx_len: usize) -> bool {
    reply_len > 1 || last_tx_len <= ACK_SUPPRESSION_THRESHOLD
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn ping_response_matches_official_wire_bytes() {
        let frame = BridgeFrame::ping_response(BridgeVersion::V1_0);
        let wire = frame.encode().unwrap();
        assert_eq!(&wire[..], b"P\x00\x02\x01\x00");
        assert_eq!(frame.parse_ping_version().unwrap(), BridgeVersion::V1_0);
    }

    #[test]
    fn ack_suppression_rule() {
        // Small command (<= 500B): 1-byte ACK IS forwarded
        assert!(should_forward_reply_to_tcp(1, 6));
        assert!(should_forward_reply_to_tcp(1, 500));
        // Large bulk chunk (> 500B): 1-byte ACK is SUPPRESSED
        assert!(!should_forward_reply_to_tcp(1, 501));
        assert!(!should_forward_reply_to_tcp(1, 1024));
        // Multi-byte reply is ALWAYS forwarded regardless of last_tx_len
        assert!(should_forward_reply_to_tcp(9, 1024));
    }

    #[tokio::test]
    async fn async_read_write_roundtrip() {
        let f1 = BridgeFrame::ping_request();
        let f2 = BridgeFrame::laser(Bytes::from_static(&[0x01, 0x02, 0x03, 0x04])).unwrap();

        let mut wire = Vec::new();
        write_frame(&mut wire, &f1).await.unwrap();
        write_frame(&mut wire, &f2).await.unwrap();

        let mut cursor = Cursor::new(wire);
        assert_eq!(read_frame(&mut cursor).await.unwrap(), f1);
        assert_eq!(read_frame(&mut cursor).await.unwrap(), f2);
        assert!(matches!(
            read_frame(&mut cursor).await,
            Err(BridgeProtoError::Eof)
        ));
    }
}
