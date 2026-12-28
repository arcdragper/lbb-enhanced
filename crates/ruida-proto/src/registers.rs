//! Strictly allowlisted read-only Ruida memory registers (`0xDA 0x00 <u14 addr>`)
//! and response parsers for machine identity, health, coordinates, and lifetime counters.

use serde::{Deserialize, Serialize};

use crate::encoding::{decode_i32, decode_u14, decode_u35, encode_u14};
use crate::RuidaError;

/// Allowlisted Ruida controller memory registers that are strictly read-only.
///
/// Every variant maps to a `0xDA 0x00 <u14>` read query. None of these cause motion,
/// write flash/EEPROM, or fire the laser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadOnlyRegister {
    /// `0x02FE` — Controller hardware Card ID (e.g. RDC6442G).
    CardId,
    /// `0x02FF` — Null-terminated ASCII mainboard firmware/version string.
    MainboardVersion,
    /// `0x0200` — Machine operational status flags (idle/running/paused/interlocks).
    MachineStatus,
    /// `0x0026` — Axis 1 (X) bed range in micrometers.
    BedRangeX,
    /// `0x0036` — Axis 2 (Y) bed range in micrometers.
    BedRangeY,
    /// `0x0221` — Current X head position in micrometers.
    PosX,
    /// `0x0231` — Current Y head position in micrometers.
    PosY,
    /// `0x0241` — Current Z head position in micrometers.
    PosZ,
    /// `0x0251` — Current U axis position in micrometers.
    PosU,
    /// `0x0201` — Total controller power-on time in seconds.
    TotalOpenTime,
    /// `0x0202` — Cumulative job run time in seconds.
    TotalWorkTime,
    /// `0x0203` — Cumulative completed/started work count.
    TotalWorkNumber,
    /// `0x0205` — Number of documents currently stored on controller flash.
    TotalDocNumber,
    /// `0x0206` — Total controller flash storage (bytes).
    FlashTotalSpace,
    /// `0x0207` — Free controller flash storage (bytes).
    FlashFreeSpace,
    /// `0x0208` — Previous job execution duration in seconds.
    PreviousWorkTime,
    /// `0x0211` — Cumulative Laser Tube 1 firing time in seconds.
    TotalLaserWorkTime1,
    /// `0x0217` — Cumulative Laser Tube 2 firing time in seconds.
    TotalLaserWorkTime2,
    /// `0x0223` — Cumulative X axis travel distance in meters.
    TotalTravelX,
    /// `0x0233` — Cumulative Y axis travel distance in meters.
    TotalTravelY,
}

impl ReadOnlyRegister {
    /// Compact default set of safe telemetry registers for `inspect-laser`.
    pub const DEFAULT_INSPECT_SET: &'static [ReadOnlyRegister] = &[
        Self::MainboardVersion,
        Self::CardId,
        Self::MachineStatus,
        Self::BedRangeX,
        Self::BedRangeY,
        Self::PosX,
        Self::PosY,
        Self::PosZ,
        Self::TotalOpenTime,
        Self::TotalWorkTime,
        Self::TotalLaserWorkTime1,
        Self::TotalWorkNumber,
        Self::PreviousWorkTime,
        Self::TotalDocNumber,
        Self::FlashTotalSpace,
        Self::FlashFreeSpace,
        Self::TotalTravelX,
        Self::TotalTravelY,
    ];

    /// Minimal 3-register probe (identity + status only) for ultra-conservative first contact.
    pub const MINIMAL_SET: &'static [ReadOnlyRegister] = &[
        Self::MainboardVersion,
        Self::CardId,
        Self::MachineStatus,
    ];

    pub const fn address(self) -> u16 {
        match self {
            Self::BedRangeX => 0x0026,
            Self::BedRangeY => 0x0036,
            Self::MachineStatus => 0x0200,
            Self::TotalOpenTime => 0x0201,
            Self::TotalWorkTime => 0x0202,
            Self::TotalWorkNumber => 0x0203,
            Self::TotalDocNumber => 0x0205,
            Self::FlashTotalSpace => 0x0206,
            Self::FlashFreeSpace => 0x0207,
            Self::PreviousWorkTime => 0x0208,
            Self::TotalLaserWorkTime1 => 0x0211,
            Self::TotalLaserWorkTime2 => 0x0217,
            Self::PosX => 0x0221,
            Self::TotalTravelX => 0x0223,
            Self::PosY => 0x0231,
            Self::TotalTravelY => 0x0233,
            Self::PosZ => 0x0241,
            Self::PosU => 0x0251,
            Self::CardId => 0x02FE,
            Self::MainboardVersion => 0x02FF,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::CardId => "Card ID",
            Self::MainboardVersion => "Mainboard Version",
            Self::MachineStatus => "Machine Status",
            Self::BedRangeX => "Bed Range X",
            Self::BedRangeY => "Bed Range Y",
            Self::PosX => "Head Position X",
            Self::PosY => "Head Position Y",
            Self::PosZ => "Head Position Z",
            Self::PosU => "Head Position U",
            Self::TotalOpenTime => "Total Power-On Time",
            Self::TotalWorkTime => "Total Work Time",
            Self::TotalWorkNumber => "Total Work Count",
            Self::TotalDocNumber => "Stored Files",
            Self::FlashTotalSpace => "Flash Total Space",
            Self::FlashFreeSpace => "Flash Free Space",
            Self::PreviousWorkTime => "Previous Job Time",
            Self::TotalLaserWorkTime1 => "Tube 1 Firing Time",
            Self::TotalLaserWorkTime2 => "Tube 2 Firing Time",
            Self::TotalTravelX => "X Total Travel",
            Self::TotalTravelY => "Y Total Travel",
        }
    }

    pub fn from_address(addr: u16) -> Option<Self> {
        match addr {
            0x0026 => Some(Self::BedRangeX),
            0x0036 => Some(Self::BedRangeY),
            0x0200 => Some(Self::MachineStatus),
            0x0201 => Some(Self::TotalOpenTime),
            0x0202 => Some(Self::TotalWorkTime),
            0x0203 => Some(Self::TotalWorkNumber),
            0x0205 => Some(Self::TotalDocNumber),
            0x0206 => Some(Self::FlashTotalSpace),
            0x0207 => Some(Self::FlashFreeSpace),
            0x0208 => Some(Self::PreviousWorkTime),
            0x0211 => Some(Self::TotalLaserWorkTime1),
            0x0217 => Some(Self::TotalLaserWorkTime2),
            0x0221 => Some(Self::PosX),
            0x0223 => Some(Self::TotalTravelX),
            0x0231 => Some(Self::PosY),
            0x0233 => Some(Self::TotalTravelY),
            0x0241 => Some(Self::PosZ),
            0x0251 => Some(Self::PosU),
            0x02FE => Some(Self::CardId),
            0x02FF => Some(Self::MainboardVersion),
            _ => None,
        }
    }

    /// Build the 4-byte unswizzled `0xDA 0x00 <u14>` read command.
    pub const fn to_unswizzled_query(self) -> [u8; 4] {
        let [hi, lo] = encode_u14(self.address());
        [0xDA, 0x00, hi, lo]
    }
}

/// Decoded interpretation of Ruida register `0x0200` (Machine Status).
///
/// Always retains `raw` so controller-specific status bits are never hidden.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineStatusBits {
    pub raw: u64,
    pub state_hint: String,
    pub is_moving: bool,
    pub is_paused: bool,
    pub job_running: bool,
}

impl MachineStatusBits {
    pub fn from_raw(raw: u64) -> Self {
        // Verified live on Ruida RDLC-V8.01.68 (RDC6442G):
        // - 0x00000000: idle / ready (fresh power-on)
        // - 0x00010600: idle / ready (job done: bit 9 = 0x0200 set, low byte = 0x00)
        // - 0x00010401: running / active job (bit 0 = 0x01 set)
        // - 0x00010405: running / finishing return (bit 0 = 0x01 + bit 2 = 0x04 set)
        // - bit 1 (0x02): paused / hold
        // - bit 4 (0x10): moving (IsMove)
        // Also supports MeerK40t emulator conventions (21=busy, 22=idle, 23=hold).
        let low = (raw & 0xFF) as u8;
        let (state_hint, is_moving, is_paused, job_running) = match raw {
            0 => ("idle/ready (0x00)".to_string(), false, false, false),
            22 => ("idle/ready (emu 22 / 0x16)".to_string(), false, false, false),
            21 => ("running/busy (21 / 0x15)".to_string(), true, false, true),
            23 => ("paused/hold (23 / 0x17)".to_string(), false, true, true),
            _ if low == 0 => {
                let job_done = (raw & 0x0200) != 0;
                let hint = if job_done {
                    format!("idle/ready · job done (0x{raw:08X})")
                } else {
                    format!("idle/ready (0x{raw:08X})")
                };
                (hint, false, false, false)
            }
            _ => {
                let job_running = (raw & 0x01) != 0;
                let is_paused = (raw & 0x02) != 0;
                let is_finishing = (raw & 0x04) != 0;
                let is_moving = (raw & 0x10) != 0 || is_finishing;
                let mut flags = Vec::new();
                if job_running {
                    flags.push("running");
                }
                if is_paused {
                    flags.push("paused");
                }
                if is_finishing {
                    flags.push("finishing");
                } else if is_moving {
                    flags.push("moving");
                }
                let hint = if flags.is_empty() {
                    format!("flags=0x{raw:08X} (low=0x{low:02X})")
                } else {
                    format!("{} (0x{raw:08X})", flags.join("|"))
                };
                (hint, is_moving, is_paused, job_running)
            }
        };
        Self {
            raw,
            state_hint,
            is_moving,
            is_paused,
            job_running,
        }
    }
}

/// Typed value parsed from a `0xDA 0x01 <addr_hi> <addr_lo> <value...>` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RegisterValue {
    MachineStatus(MachineStatusBits),
    CardId(u32),
    Text(String),
    Millimeters(f64),
    Meters(u64),
    DurationSecs(u64),
    DurationMs(u64),
    Bytes(u64),
    Count(u64),
    Raw(Vec<u8>),
}

impl std::fmt::Display for RegisterValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MachineStatus(s) => write!(f, "{} [raw=0x{:08X}]", s.state_hint, s.raw),
            Self::CardId(id) => write!(f, "0x{id:08X}"),
            Self::Text(t) => write!(f, "{t}"),
            Self::Millimeters(mm) => write!(f, "{mm:.3} mm"),
            Self::Meters(m) => write!(f, "{m} m"),
            Self::DurationSecs(secs) => {
                let h = secs / 3600;
                let m = (secs % 3600) / 60;
                let s = secs % 60;
                write!(f, "{h}h {m:02}m {s:02}s ({secs}s)")
            }
            Self::DurationMs(ms) => {
                let total_s = ms / 1000;
                let rem_ms = ms % 1000;
                let h = total_s / 3600;
                let m = (total_s % 3600) / 60;
                let s = total_s % 60;
                if h > 0 {
                    write!(f, "{h}h {m:02}m {s:02}.{rem_ms:03}s ({ms} ms)")
                } else {
                    write!(f, "{m}m {s:02}.{rem_ms:03}s ({ms} ms)")
                }
            }
            Self::Bytes(b) => write!(f, "{b} bytes ({:.2} MiB)", (*b as f64) / (1024.0 * 1024.0)),
            Self::Count(c) => write!(f, "{c}"),
            Self::Raw(bytes) => write!(f, "{bytes:02X?}"),
        }
    }
}

/// Parse an unswizzled `0xDA 0x01 <addr_hi> <addr_lo> <value...>` controller response.
pub fn parse_da01_reply(unswizzled: &[u8]) -> Result<(u16, RegisterValue), RuidaError> {
    if unswizzled.len() < 4 || unswizzled[0] != 0xDA || unswizzled[1] != 0x01 {
        return Err(RuidaError::InvalidReplyHeader(unswizzled.to_vec()));
    }
    let addr = decode_u14([unswizzled[2], unswizzled[3]]);
    let body = &unswizzled[4..];

    let Some(reg) = ReadOnlyRegister::from_address(addr) else {
        return Ok((addr, RegisterValue::Raw(body.to_vec())));
    };

    if matches!(reg, ReadOnlyRegister::MainboardVersion) {
        let trimmed = body
            .split(|&b| b == 0)
            .next()
            .unwrap_or(body);
        let text = String::from_utf8_lossy(trimmed).trim().to_string();
        return Ok((addr, RegisterValue::Text(text)));
    }

    if body.len() < 5 {
        return Err(RuidaError::TruncatedReply {
            addr,
            len: body.len(),
        });
    }
    let arr: [u8; 5] = [body[0], body[1], body[2], body[3], body[4]];
    let uval = decode_u35(arr);
    let ival = decode_i32(arr);

    let val = match reg {
        ReadOnlyRegister::MachineStatus => {
            RegisterValue::MachineStatus(MachineStatusBits::from_raw(uval))
        }
        ReadOnlyRegister::CardId => RegisterValue::CardId((uval & 0xFFFF_FFFF) as u32),
        ReadOnlyRegister::BedRangeX
        | ReadOnlyRegister::BedRangeY
        | ReadOnlyRegister::PosX
        | ReadOnlyRegister::PosY
        | ReadOnlyRegister::PosZ
        | ReadOnlyRegister::PosU => RegisterValue::Millimeters(f64::from(ival) / 1000.0),
        ReadOnlyRegister::TotalOpenTime
        | ReadOnlyRegister::TotalWorkTime
        | ReadOnlyRegister::TotalLaserWorkTime1
        | ReadOnlyRegister::TotalLaserWorkTime2 => RegisterValue::DurationSecs(uval),
        ReadOnlyRegister::PreviousWorkTime => RegisterValue::DurationMs(uval),
        ReadOnlyRegister::TotalWorkNumber | ReadOnlyRegister::TotalDocNumber => {
            RegisterValue::Count(uval)
        }
        ReadOnlyRegister::FlashTotalSpace | ReadOnlyRegister::FlashFreeSpace => {
            RegisterValue::Bytes(uval)
        }
        ReadOnlyRegister::TotalTravelX | ReadOnlyRegister::TotalTravelY => {
            RegisterValue::Meters(uval)
        }
        ReadOnlyRegister::MainboardVersion => unreachable!(),
    };

    Ok((addr, val))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::encode_u35;

    #[test]
    fn parse_integer_and_text_replies() {
        // PosX = 123.450 mm = 123_450 um
        let mut reply = vec![0xDA, 0x01];
        reply.extend_from_slice(&encode_u14(ReadOnlyRegister::PosX.address()));
        reply.extend_from_slice(&encode_u35(123_450));
        let (addr, val) = parse_da01_reply(&reply).unwrap();
        assert_eq!(addr, 0x0221);
        assert_eq!(val, RegisterValue::Millimeters(123.45));

        // MainboardVersion = "RDC6442G\0"
        let mut ver = vec![0xDA, 0x01];
        ver.extend_from_slice(&encode_u14(ReadOnlyRegister::MainboardVersion.address()));
        ver.extend_from_slice(b"RDC6442G\0");
        let (addr, val) = parse_da01_reply(&ver).unwrap();
        assert_eq!(addr, 0x02FF);
        assert_eq!(val, RegisterValue::Text("RDC6442G".to_string()));
    }

    #[test]
    fn rdlc_v8_machine_status_bits_decode_accurately() {
        // Real RDLC-V8.01.68 post-job idle status (0x00010600)
        let idle_done = MachineStatusBits::from_raw(0x0001_0600);
        assert!(!idle_done.job_running);
        assert!(!idle_done.is_paused);
        assert!(!idle_done.is_moving);
        assert!(idle_done.state_hint.contains("idle/ready · job done"));

        // Real RDLC-V8.01.68 running status (0x00010401)
        let running = MachineStatusBits::from_raw(0x0001_0401);
        assert!(running.job_running);
        assert!(!running.is_paused);
        assert!(running.state_hint.contains("running"));

        // Real RDLC-V8.01.68 finishing status (0x00010405: bit 0 + bit 2)
        let finishing = MachineStatusBits::from_raw(0x0001_0405);
        assert!(finishing.job_running);
        assert!(!finishing.is_paused);
        assert!(finishing.is_moving);
        assert!(finishing.state_hint.contains("finishing"));
    }
}
