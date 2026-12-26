//! Structured internal event bus emitted by `bridge-core` for telemetry & UI subscribers.

use std::net::SocketAddr;
use std::time::Duration;

use ruida_proto::{CommandSafety, JobPreview};
use serde::{Deserialize, Serialize};

/// Discrete operational and transport events broadcast by [`crate::BridgeServer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BridgeEvent {
    ClientConnected {
        peer: SocketAddr,
    },
    ClientDisconnected {
        peer: SocketAddr,
        reason: String,
    },
    PingResponded {
        peer: SocketAddr,
        version: String,
    },
    LaserPacketSent {
        payload_len: usize,
        safety: CommandSafety,
    },
    LaserReplyReceived {
        reply_len: usize,
        forwarded_to_tcp: bool,
        rtt_ms: f64,
    },
    CommandBlockedBySafetyMode {
        peer: SocketAddr,
        payload_len: usize,
        safety: CommandSafety,
        first_unswizzled_byte: Option<u8>,
    },
    NonAckReceived {
        expected: u8,
        actual: u8,
    },
    LaserTimeout {
        waited: Duration,
    },
    JobStarted {
        job: JobPreview,
    },
    JobUpdated {
        job: JobPreview,
    },
    JobFinished {
        job: JobPreview,
    },
}
