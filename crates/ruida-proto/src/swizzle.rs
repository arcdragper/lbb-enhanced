//! Ruida byte swizzling/unswizzling and 16-bit UDP checksum framing.

use crate::RuidaError;

/// Standard magic byte for Ruida RDC644XG / RDC6442G / RDC6445G controllers.
pub const DEFAULT_MAGIC: u8 = 0x88;

/// Magic byte used by RDC634XG variants.
pub const MAGIC_634XG: u8 = 0x11;

/// Unswizzled single-byte Ruida control tokens.
pub const TOKEN_ACK: u8 = 0xCC; // Swizzles to 0xC6 with magic 0x88
pub const TOKEN_ERR: u8 = 0xCD; // Swizzles to 0x46 with magic 0x88
pub const TOKEN_KEEPALIVE: u8 = 0xCE;
pub const TOKEN_CHECKSUM_FAIL: u8 = 0xCF;

/// Swizzle a single byte using the Ruida transform:
/// 1. Swap bit 7 (MSB) and bit 0 (LSB).
/// 2. XOR with controller `magic`.
/// 3. Wrapping add 1 (mod 256).
#[inline]
pub const fn swizzle_byte(b: u8, magic: u8) -> u8 {
    let swapped = (b & 0x7E) | ((b & 0x01) << 7) | ((b & 0x80) >> 7);
    (swapped ^ magic).wrapping_add(1)
}

/// Inverse of [`swizzle_byte`].
#[inline]
pub const fn unswizzle_byte(b: u8, magic: u8) -> u8 {
    let x = b.wrapping_sub(1) ^ magic;
    (x & 0x7E) | ((x & 0x01) << 7) | ((x & 0x80) >> 7)
}

/// Compute the 16-bit arithmetic byte-sum checksum used by Ruida UDP packets.
///
/// Note: Over UDP (`:50200`), the checksum is calculated over the **swizzled** payload bytes.
#[inline]
pub fn checksum(swizzled_payload: &[u8]) -> u16 {
    let sum: u32 = swizzled_payload.iter().map(|&b| u32::from(b)).sum();
    (sum & 0xFFFF) as u16
}

/// Precomputed 256-byte lookup-table codec for a specific Ruida magic byte.
#[derive(Debug, Clone)]
pub struct SwizzleCodec {
    magic: u8,
    encode_lut: [u8; 256],
    decode_lut: [u8; 256],
}

impl Default for SwizzleCodec {
    fn default() -> Self {
        Self::new(DEFAULT_MAGIC)
    }
}

impl SwizzleCodec {
    pub fn new(magic: u8) -> Self {
        let mut encode_lut = [0u8; 256];
        let mut decode_lut = [0u8; 256];
        for i in 0..256 {
            let b = i as u8;
            encode_lut[i] = swizzle_byte(b, magic);
            decode_lut[i] = unswizzle_byte(b, magic);
        }
        Self {
            magic,
            encode_lut,
            decode_lut,
        }
    }

    pub const fn magic(&self) -> u8 {
        self.magic
    }

    /// Expected swizzled 1-byte ACK value on the wire (e.g. `0xC6` for magic `0x88`).
    pub const fn ack_wire_byte(&self) -> u8 {
        self.encode_lut[TOKEN_ACK as usize]
    }

    /// Expected swizzled 1-byte ERR value on the wire (e.g. `0x46` for magic `0x88`).
    pub const fn err_wire_byte(&self) -> u8 {
        self.encode_lut[TOKEN_ERR as usize]
    }

    /// Expected swizzled 1-byte checksum-fail value on the wire.
    pub const fn checksum_fail_wire_byte(&self) -> u8 {
        self.encode_lut[TOKEN_CHECKSUM_FAIL as usize]
    }

    pub fn swizzle(&self, unswizzled: &[u8]) -> Vec<u8> {
        unswizzled
            .iter()
            .map(|&b| self.encode_lut[b as usize])
            .collect()
    }

    pub fn unswizzle(&self, swizzled: &[u8]) -> Vec<u8> {
        swizzled
            .iter()
            .map(|&b| self.decode_lut[b as usize])
            .collect()
    }

    /// Encode an unswizzled Ruida command into a Host → Controller UDP datagram:
    /// `[checksum_hi, checksum_lo] + swizzle(unswizzled)`.
    pub fn encode_udp_packet(&self, unswizzled: &[u8]) -> Vec<u8> {
        let swizzled = self.swizzle(unswizzled);
        let csum = checksum(&swizzled);
        let mut out = Vec::with_capacity(2 + swizzled.len());
        out.extend_from_slice(&csum.to_be_bytes());
        out.extend_from_slice(&swizzled);
        out
    }

    /// Verify the 2-byte big-endian checksum of a Host → Controller UDP datagram
    /// and return the unswizzled payload.
    pub fn decode_udp_packet(&self, raw_udp: &[u8]) -> Result<Vec<u8>, RuidaError> {
        if raw_udp.len() < 3 {
            return Err(RuidaError::PacketTooShort { len: raw_udp.len() });
        }
        let expected = u16::from_be_bytes([raw_udp[0], raw_udp[1]]);
        let swizzled = &raw_udp[2..];
        let actual = checksum(swizzled);
        if expected != actual {
            return Err(RuidaError::ChecksumMismatch { expected, actual });
        }
        Ok(self.unswizzle(swizzled))
    }

    /// Encode a Controller → Host UDP reply (swizzled, no 2-byte checksum).
    pub fn encode_reply(&self, unswizzled: &[u8]) -> Vec<u8> {
        self.swizzle(unswizzled)
    }

    /// Decode a Controller → Host UDP reply (unswizzle without checksum header).
    pub fn decode_reply(&self, raw_reply: &[u8]) -> Vec<u8> {
        self.unswizzle(raw_reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_256_bytes() {
        for magic in [0x88u8, 0x11, 0x33, 0x77, 0x00, 0xFF] {
            let codec = SwizzleCodec::new(magic);
            for b in 0u8..=255 {
                let s = swizzle_byte(b, magic);
                let u = unswizzle_byte(s, magic);
                assert_eq!(u, b, "roundtrip failed for magic=0x{magic:02X}, b=0x{b:02X}");
                assert_eq!(codec.swizzle(&[b]), vec![s]);
                assert_eq!(codec.unswizzle(&[s]), vec![b]);
            }
        }
    }

    #[test]
    fn known_ruida_88_wire_tokens() {
        let codec = SwizzleCodec::new(0x88);
        assert_eq!(codec.ack_wire_byte(), 0xC6);
        assert_eq!(codec.err_wire_byte(), 0x46);
        assert_eq!(codec.unswizzle(&[0xC6]), vec![TOKEN_ACK]);
        assert_eq!(codec.unswizzle(&[0x46]), vec![TOKEN_ERR]);
    }

    #[test]
    fn udp_packet_checksum_and_decode() {
        let codec = SwizzleCodec::default();
        let query = [0xDA, 0x00, 0x05, 0x7E]; // Read Card ID
        let wire = codec.encode_udp_packet(&query);
        assert_eq!(wire.len(), 6);
        let decoded = codec.decode_udp_packet(&wire).unwrap();
        assert_eq!(decoded, query);

        // Corrupt a payload byte -> must fail checksum
        let mut bad = wire.clone();
        bad[3] ^= 0x01;
        assert!(matches!(
            codec.decode_udp_packet(&bad),
            Err(RuidaError::ChecksumMismatch { .. })
        ));
    }
}
