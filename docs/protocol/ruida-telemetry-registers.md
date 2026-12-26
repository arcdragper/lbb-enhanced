# Verified Ruida Read-Only Telemetry Registers (`RDLC-V8.01.68`)

Ground-truth read-only register map verified live against a Ruida **RDC6442G** (`Card ID: 0x65106510`, `Mainboard Version: RDLC-V8.01.68`, swizzle magic `0x88`, wire ACK `0xC6`) via LightBurn Bridge `v1.0` (`192.168.5.153:5005`).

## Query & Reply Wire Format

- **Query (`0xDA 0x00`):** 4 unswizzled bytes `[0xDA, 0x00, addr_hi_7bit, addr_lo_7bit]` → swizzled with magic (`0x88`) → prepended with 2-byte big-endian sum checksum of the **swizzled** bytes → 6 bytes UDP payload (`:50200`).
- **Reply 1 (ACK):** 1 swizzled byte (`0xC6` = `swizzle(0xCC, 0x88)`), no checksum.
- **Reply 2 (Data):** `[0xDA, 0x01, addr_hi_7bit, addr_lo_7bit, value...]` swizzled with magic (`0x88`), no checksum.
  - Numeric values use Ruida's 5-byte 7-bit packed encoding (`u35` / signed `i32`).
  - `MainboardVersion` (`0x02FF`) returns a null-terminated ASCII string.

## Verified Register Table

| Address | 7-bit Bytes | Name | Encoding / Units | Observed Live Value |
|---|---|---|---|---|
| `0x02FF` | `05 7F` | Mainboard Version | Null-terminated ASCII | `RDLC-V8.01.68` |
| `0x02FE` | `05 7E` | Card ID | `u32` (5B packed) | `0x65106510` |
| `0x0200` | `04 00` | Machine Status | Bitmask (`0x00` = idle/ready) | `0x00000000` |
| `0x0026` | `00 26` | Bed Range X | `i32` µm (`÷ 1000` = mm) | `900.000 mm` |
| `0x0036` | `00 36` | Bed Range Y | `i32` µm (`÷ 1000` = mm) | `600.000 mm` |
| `0x0221` | `04 21` | Head Position X | `i32` µm (`÷ 1000` = mm) | `880.122 mm` |
| `0x0231` | `04 31` | Head Position Y | `i32` µm (`÷ 1000` = mm) | `0.038 mm` |
| `0x0241` | `04 41` | Head Position Z | `i32` µm (`3000.000 mm` sentinel if no Z) | `3000.000 mm` |
| `0x0201` | `04 01` | Total Power-On Time | `u35` seconds (increments per minute) | `3439h 14m 00s` |
| `0x0202` | `04 02` | Total Work Time | `u35` seconds | `1116h 29m 46s` |
| `0x0211` | `04 11` | Tube 1 Firing Time | `u35` seconds | `920h 23m 54s` |
| `0x0203` | `04 03` | Total Work Count | `u35` jobs | `14465` |
| `0x0208` | `04 08` | Previous Job Time | **`u35` milliseconds** *(verified!)* | `924103 ms` (`15m 24.103s`) |
| `0x0205` | `04 05` | Stored Flash Files | `u35` count | `2` |
| `0x0206` | `04 06` | Flash Total Space | `u35` bytes | `132.00 MiB` |
| `0x0207` | `04 07` | Flash Free Space | `u35` bytes | `94.62 MiB` |
| `0x0223` | `04 23` | X Total Travel | `u35` meters | `186,731 m` |
| `0x0233` | `04 33` | Y Total Travel | `u35` meters | `72,486 m` |

## Hardware Notes Discovered Live
- **`0x0200` (Machine Status):** Real `RDLC-V8.01.68` returns `0x00000000` when idle (unlike MeerK40t's emulator which returns `22` / `0x16`). Active running/paused/interlock bit values should be recorded during a real (or dry-run) job.
- **`0x0208` (Previous Job Time):** Reported in **milliseconds** (`ms`), not seconds.
- **`0x0217` (Tube 2 Firing Time):** Returned `0xF2390000` on this single-tube RDC6442G; excluded from the default single-tube inspection set.
