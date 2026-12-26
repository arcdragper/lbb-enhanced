# LightBurn Bridge Protocol & Appliance Specifications

This directory contains clean-room technical specifications documenting the wire protocols, network topology, and operational behavior of the LightBurn Bridge (`LightBurnBridge-v1.0-RC4`), derived for cross-platform interoperability in `lbb-enhanced`.

> **Clean-room note:** No proprietary code or assets from LightBurn are included in this repository. These documents specify observable wire formats, port assignments, state machines, and behavioral contracts so `lbb-enhanced` can be implemented from scratch in Rust.

## Documents

1. **[Bridge Relay Protocol (`bridge-relay-protocol.md`)](bridge-relay-protocol.md)**
   - TCP `:5005` wire framing (`'P'` discovery/ping and `'L'` laser data relay)
   - UDP `:50200` / `:40200` Ruida transport pairing
   - Stop-and-wait lockstep, dynamic ACK learning, and the **ACK-suppression optimization (`last_len > 500`)** that makes LightBurn Bridge fast over Wi-Fi
   - Edge cases, timeouts, and Rust implementation improvements

2. **[Bridge Camera Protocol (`bridge-camera-protocol.md`)](bridge-camera-protocol.md)**
   - TCP `:5006` experimental camera streaming protocol present in RC4 (`'T'` thumbnail push + `'F'` on-demand full JPEG frame)
   - Deferred to post-v1 in `lbb-enhanced`, documented here for completeness

3. **[Appliance Architecture (`appliance-architecture.md`)](appliance-architecture.md)**
   - Official Raspberry Pi image partition layout, systemd services, port map, NetworkManager `eth0` subnet derivation, `/boot/bridge.json` & `/boot/wifi.txt` schemas, `/mnt/lbproc` IPC, and Bottle web dashboard routes
   - Feature comparison: what `lbb-enhanced` keeps for wire compatibility, enhances, or intentionally replaces for cross-platform portability

## Remaining Live Verification Checklist (Phase 0.2)

Static analysis of `LightBurnBridge-v1.0-RC4.img.xz` uncovered the entire bridge-side state machine. The following client-side behaviors in LightBurn Desktop should still be confirmed with a quick live packet capture against the Raspberry Pi Bridge + Ruida controller:

- [ ] **Exact `'P'` probe payload** sent by LightBurn during Bridge Discovery (expected: `0x50` + non-zero 2-byte length + payload bytes) and whether LightBurn probes `lightburnbridge.local` via mDNS, scans the `/24` subnet on TCP `:5005`, or both.
- [ ] **Multi-byte Ruida responses**: confirm whether Ruida always sends a 1-byte ACK (`0xC6`) *in addition to* multi-byte query replies, and in what order (before vs. after the data datagram).
- [ ] **Session boundaries**: confirm when LightBurn opens/closes TCP `:5005` connections (per command, per job, or persistent idle connection).
- [ ] **Controller magic byte**: confirm your specific Ruida DSP model's swizzle key (commonly `0x88` for RDC644XG) for passive `.rd` Deep Packet Inspection.
