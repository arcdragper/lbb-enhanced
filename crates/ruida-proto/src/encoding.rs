//! Ruida 7-bit packed integer codecs (`u14` / `i14` / `u35` / `i32`).
//!
//! Because Ruida uses the high bit (`0x80`) to distinguish command opcodes from
//! parameter bytes, all multi-byte numeric parameters carry 7 bits per byte
//! (most-significant 7-bit group first).

/// Encode a 14-bit unsigned value (e.g. memory register address or file number) into 2 bytes.
#[inline]
pub const fn encode_u14(val: u16) -> [u8; 2] {
    [((val >> 7) & 0x7F) as u8, (val & 0x7F) as u8]
}

/// Decode a 2-byte 14-bit unsigned integer.
#[inline]
pub const fn decode_u14(bytes: [u8; 2]) -> u16 {
    (((bytes[0] & 0x7F) as u16) << 7) | ((bytes[1] & 0x7F) as u16)
}

/// Decode a 2-byte signed 14-bit two's-complement integer (used for relative coordinates).
#[inline]
pub const fn decode_i14(bytes: [u8; 2]) -> i16 {
    let raw = decode_u14(bytes);
    if (raw & 0x2000) != 0 {
        (raw | 0xC000) as i16
    } else {
        raw as i16
    }
}

/// Encode up to 35 bits (typically a 32-bit coordinate or counter) into 5 7-bit bytes.
#[inline]
pub const fn encode_u35(val: u64) -> [u8; 5] {
    [
        ((val >> 28) & 0x7F) as u8,
        ((val >> 21) & 0x7F) as u8,
        ((val >> 14) & 0x7F) as u8,
        ((val >> 7) & 0x7F) as u8,
        (val & 0x7F) as u8,
    ]
}

/// Decode a 5-byte 35-bit unsigned integer.
#[inline]
pub const fn decode_u35(bytes: [u8; 5]) -> u64 {
    (((bytes[0] & 0x7F) as u64) << 28)
        | (((bytes[1] & 0x7F) as u64) << 21)
        | (((bytes[2] & 0x7F) as u64) << 14)
        | (((bytes[3] & 0x7F) as u64) << 7)
        | ((bytes[4] & 0x7F) as u64)
}

/// Decode a 5-byte Ruida 32-bit signed integer (e.g. absolute axis coordinates in µm).
#[inline]
pub const fn decode_i32(bytes: [u8; 5]) -> i32 {
    (decode_u35(bytes) & 0xFFFF_FFFF) as u32 as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_address_u14_encoding() {
        // 0x02FE (Card ID) -> [0x05, 0x7E]
        assert_eq!(encode_u14(0x02FE), [0x05, 0x7E]);
        assert_eq!(decode_u14([0x05, 0x7E]), 0x02FE);

        // 0x0200 (Machine Status) -> [0x04, 0x00]
        assert_eq!(encode_u14(0x0200), [0x04, 0x00]);
        assert_eq!(decode_u14([0x04, 0x00]), 0x0200);

        // 0x02FF (Mainboard Version) -> [0x05, 0x7F]
        assert_eq!(encode_u14(0x02FF), [0x05, 0x7F]);
    }

    #[test]
    fn u35_and_signed_i32_roundtrip() {
        for v in [0u64, 1, 22, 320_000, 0x6500_6500, 0xFFFF_FFFF] {
            let enc = encode_u35(v);
            assert!(enc.iter().all(|&b| b < 0x80));
            assert_eq!(decode_u35(enc), v);
        }
        let neg: i32 = -12500;
        let enc = encode_u35((neg as u32) as u64);
        assert_eq!(decode_i32(enc), neg);
    }
}
