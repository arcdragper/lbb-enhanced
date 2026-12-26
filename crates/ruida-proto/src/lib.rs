//! Clean-room Ruida DSP protocol codec, command safety classifier, and read-only telemetry parser.
//!
//! Safety design:
//! - Outbound read-only inspection APIs accept [`ReadOnlyPacket`], which can *only* be
//!   constructed from [`ReadOnlyRegister`] memory read queries (`0xDA 0x00 <addr>`).
//! - Any arbitrary command stream passing through the bridge is classified fail-closed by
//!   [`classify_unswizzled_command`]: unknown or write/cut opcodes are always treated as
//!   [`CommandSafety::WriteOrHazardous`].

pub mod encoding;
pub mod job_dpi;
pub mod registers;
pub mod safety;
pub mod swizzle;

use thiserror::Error;

pub use encoding::{decode_i14, decode_i32, decode_u14, decode_u35, encode_u14, encode_u35};
pub use job_dpi::{
    JobDpiEvent, JobLayer, JobPreview, JobStatus, JobStreamParser, VectorSegment,
    MAX_PREVIEW_SEGMENTS,
};
pub use registers::{
    parse_da01_reply, MachineStatusBits, ReadOnlyRegister, RegisterValue,
};
pub use safety::{classify_unswizzled_command, CommandSafety, ReadOnlyPacket};
pub use swizzle::{
    checksum, SwizzleCodec, DEFAULT_MAGIC, MAGIC_634XG, TOKEN_ACK, TOKEN_CHECKSUM_FAIL,
    TOKEN_ERR, TOKEN_KEEPALIVE,
};

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RuidaError {
    #[error("UDP packet too short ({len} bytes, minimum 3)")]
    PacketTooShort { len: usize },

    #[error("UDP checksum mismatch: header=0x{expected:04X}, computed=0x{actual:04X}")]
    ChecksumMismatch { expected: u16, actual: u16 },

    #[error("unexpected reply header: expected 0xDA 0x01, got {0:02X?}")]
    InvalidReplyHeader(Vec<u8>),

    #[error("reply too short for register 0x{addr:04X}: got {len} bytes")]
    TruncatedReply { addr: u16, len: usize },
}
