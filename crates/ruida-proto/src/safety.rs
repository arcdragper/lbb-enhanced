//! Fail-closed Ruida command safety classification and type-enforced read-only packets.
//!
//! Because a physical laser cutter can cause injury or fire if sent unintended
//! firing or motion commands, `lbb-enhanced` treats every unknown or multi-command
//! payload as [`CommandSafety::WriteOrHazardous`] unless proven strictly read-only.

use serde::{Deserialize, Serialize};

use crate::registers::ReadOnlyRegister;
use crate::swizzle::{SwizzleCodec, TOKEN_ACK, TOKEN_KEEPALIVE};

/// Safety classification of an unswizzled Ruida command payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandSafety {
    /// Proven read-only query or passive keepalive/ACK (no motion, no writes, no laser emission).
    ReadOnly,
    /// Non-firing axis motion or framing command (e.g. jog/home/origin).
    MotionOnly,
    /// Laser firing, cut/engrave vectors, memory/settings write, file upload, or unknown opcode.
    /// **Fail-closed default.**
    WriteOrHazardous,
}

/// Classify a single unswizzled Ruida UDP datagram payload using a strict fail-closed policy.
///
/// Only exact, well-understood read-only packets return [`CommandSafety::ReadOnly`]:
/// - `0xDA 0x00 <hi> <lo>` (exactly 4 bytes, with `hi < 0x80` and `lo < 0x80` — single memory read)
/// - `0xDA 0x05` (exactly 2 bytes — read run info)
/// - `0xCE` (1 byte — keepalive)
/// - `0xCC` (1 byte — ACK)
///
/// Anything longer, chained with additional commands, or using any other opcode is
/// conservatively classified as [`CommandSafety::MotionOnly`] or [`CommandSafety::WriteOrHazardous`].
pub fn classify_unswizzled_command(unswizzled: &[u8]) -> CommandSafety {
    match unswizzled {
        // Strictly single 0xDA 0x00 <u14 addr> memory read (4 bytes, valid 7-bit addr bytes)
        [0xDA, 0x00, hi, lo] if *hi < 0x80 && *lo < 0x80 => CommandSafety::ReadOnly,
        // Read run info
        [0xDA, 0x05] => CommandSafety::ReadOnly,
        // Passive 1-byte keepalive or ACK
        [b] if *b == TOKEN_KEEPALIVE || *b == TOKEN_ACK => CommandSafety::ReadOnly,
        // Known non-firing motion / origin / panel key opcodes (still blocked in ReadOnly mode!)
        [0xD8 | 0xD9, ..] => CommandSafety::MotionOnly,
        // Everything else (including 0xDA 0x01 writes, 0x88/0x89/0xA8/0xA9 moves/cuts,
        // 0xC6/0xC7 power, 0xE7/0xE8 file/setup, or any multi-command packet) fails closed.
        _ => CommandSafety::WriteOrHazardous,
    }
}

/// A compile-time-enforced read-only Ruida UDP packet.
///
/// Can ONLY be constructed from a [`ReadOnlyRegister`], making it impossible for
/// read-only inspection clients to accidentally craft a motion, write, or laser-fire command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyPacket {
    register: ReadOnlyRegister,
    unswizzled: [u8; 4],
    udp_wire_bytes: Vec<u8>,
}

impl ReadOnlyPacket {
    /// Construct a swizzled, checksummed UDP packet strictly for reading `register`.
    pub fn read_register(codec: &SwizzleCodec, register: ReadOnlyRegister) -> Self {
        let unswizzled = register.to_unswizzled_query();
        debug_assert_eq!(
            classify_unswizzled_command(&unswizzled),
            CommandSafety::ReadOnly
        );
        let udp_wire_bytes = codec.encode_udp_packet(&unswizzled);
        Self {
            register,
            unswizzled,
            udp_wire_bytes,
        }
    }

    pub const fn register(&self) -> ReadOnlyRegister {
        self.register
    }

    pub const fn unswizzled(&self) -> &[u8; 4] {
        &self.unswizzled
    }

    /// Raw bytes ready to place inside a LightBurn Bridge `'L'` frame (2-byte checksum + swizzled query).
    pub fn udp_wire_bytes(&self) -> &[u8] {
        &self.udp_wire_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_allowlisted_register_classifies_read_only() {
        let codec = SwizzleCodec::default();
        for &reg in ReadOnlyRegister::DEFAULT_INSPECT_SET {
            let pkt = ReadOnlyPacket::read_register(&codec, reg);
            assert_eq!(
                classify_unswizzled_command(pkt.unswizzled()),
                CommandSafety::ReadOnly
            );
            // Verify wire round-trip
            let decoded = codec.decode_udp_packet(pkt.udp_wire_bytes()).unwrap();
            assert_eq!(decoded.as_slice(), pkt.unswizzled());
        }
    }

    #[test]
    fn writes_cuts_and_chained_commands_fail_closed() {
        // Memory write 0xDA 0x01 MUST be hazardous
        assert_eq!(
            classify_unswizzled_command(&[0xDA, 0x01, 0x04, 0x00, 0, 0, 0, 0, 0]),
            CommandSafety::WriteOrHazardous
        );
        // Cut absolute 0xA8 MUST be hazardous
        assert_eq!(
            classify_unswizzled_command(&[0xA8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            CommandSafety::WriteOrHazardous
        );
        // Chained read + another command MUST fail closed!
        assert_eq!(
            classify_unswizzled_command(&[0xDA, 0x00, 0x05, 0x7E, 0xA8, 0x00]),
            CommandSafety::WriteOrHazardous
        );
        // Empty or unknown opcode MUST fail closed
        assert_eq!(
            classify_unswizzled_command(&[]),
            CommandSafety::WriteOrHazardous
        );
        assert_eq!(
            classify_unswizzled_command(&[0xFF]),
            CommandSafety::WriteOrHazardous
        );
    }
}
