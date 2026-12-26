# Official LightBurn Bridge Appliance Architecture (`v1.0-RC4`)

This document maps the complete OS, service, network, configuration, and IPC architecture of the official Raspberry Pi appliance image (`LightBurnBridge-v1.0-RC4.img.xz`), establishing what `lbb-enhanced` keeps for compatibility versus what it replaces for cross-platform execution.

---

## 1. Image & Platform Overview

| Attribute | Value |
|---|---|
| Image Archive | `LightBurnBridge-v1.0-RC4.img.xz` (419.4 MiB compressed / 2.06 GiB uncompressed) |
| Internal Software Version | `LBBridge/version.py`: `(1, 0, 0, 'RC3')` → `"1.0.0-RC3"`; `RuidaRelay.version = (1, 0)` |
| Base OS | Raspberry Pi OS (Buster era, Python 3.7, `systemd`, `NetworkManager`, `avahi-daemon`) |
| Hostname | `lightburnbridge` (reachable via mDNS as `lightburnbridge.local`) |
| Partition 1 | Sectors `8192–532479` (256 MiB, FAT32 LBA, mounted at `/boot`) |
| Partition 2 | Sectors `532480–4323792` (1.8 GiB, ext4, mounted at `/`, auto-expanded on first boot via `/etc/rc.local`) |
| Runtime Tmpfs | `/mnt/lbproc` (`tmpfs`, `50M`, configured in `/etc/fstab`) |

---

## 2. Port Map

| Port | Proto | Service | Purpose |
|---|---|---|---|
| `5005` | TCP | `lbrelay.service` | LightBurn Desktop ↔ Bridge control & job relay + `'P'` discovery probe |
| `5006` | TCP | `lbcamera` *(disabled in RC4)* | Experimental LightBurn camera frame server (`'T'`/`'F'`) |
| `80` | TCP | `lbwebdash.service` (or `wifi-connect` during AP mode) | Minimal HTML status dashboard & systemd log viewer |
| `50200` | UDP (out) | `lbrelay.service` → Ruida | Outbound Ruida DSP command & `.rd` job datagrams |
| `40200` | UDP (in) | Ruida → `lbrelay.service` | Inbound Ruida ACKs & query responses |
| `5353` | UDP | `avahi-daemon.service` | Standard mDNS (`lightburnbridge.local`), no custom service XML |
| `22` | TCP | `ssh.service` | SSH access |

---

## 3. Systemd Services & Daemons

All LightBurn Bridge code resides in `/root/LBBridge/` as compiled Python 3.7 bytecode (`.pyc`).

| Service / Tool | Command | Responsibility |
|---|---|---|
| `lbrelay.service` | `python3 /root/LBBridge/lbrelay.pyc` | Loads `/boot/bridge.json`, configures direct Ethernet (`LBBDirect` on `eth0`), and runs `RuidaRelay` on TCP `:5005`. |
| `lbnetwork.service` | `python3 /root/LBBridge/lbnetwork.pyc` | Checks `/boot/wifi.txt` on startup; loops every `20 s` checking `iwgetid -r`; if Wi-Fi drops, stops `lbwebdash` and launches Balena `wifi-connect` captive portal AP (`LightBurn Bridge XXXX`, `300 s` timeout), then restarts `lbwebdash`. |
| `lbpistatus.service` | `python3 /root/LBBridge/lbpistatus.pyc` | Detects Raspberry Pi via `RPi.GPIO`, polls `vcgencmd get_throttled` every `180 s` (`30 s` on warning/error) for under-voltage, frequency cap, throttling, and soft temperature bits (`0, 1, 2, 3, 16, 17, 18, 19`). |
| `lbwebdash.service` | `python3 /root/LBBridge/lbwebdash.pyc --cs` | Bottle HTTP server on `0.0.0.0:80`. `--cs` enables checking `systemctl is-active` every `15 s`. |
| `lbdash` (TUI) | `sudo python3 /root/LBBridge/lbdash.pyc --cs` | Interactive `curses` console status dashboard auto-launched in `/home/pi/.profile`. |
| Helper wrappers | `/usr/local/bin/{lbrelay,lbnetwork,lbpistatus,lbwebdash}` | Convenience wrappers running `sudo journalctl -f -u <service>`. |

---

## 4. Configuration Files

### `/boot/bridge.json`
Stored on the FAT32 boot partition so users can edit it from Windows/macOS:

```json
{
  "device_type": "ruida",
  "laser_ip": "10.0.3.3",
  "ap_name": "LightBurn Bridge 695C"
}
```

- `device_type`: Currently only `"ruida"` is registered in `relay.RELAYS` (unknown values fall back to `"ruida"`). `RelayType` enum defines `Ethernet = 1` and `Serial = 2` (unused in RC4).
- `laser_ip`: Target IPv4 address of the Ruida controller (default `"10.0.3.3"`).
- `ap_name`: Auto-generated on first boot if `null`: `"LightBurn Bridge " + uuid4().hex[:4].upper()`.

### `/boot/wifi.txt` (Optional One-Shot Wi-Fi Provisioning)
Read by `lbnetwork` on startup (max first 2 lines, `key=value`):
- `ssid=<network>`
- `pass=<password>` or `password=<password>`
- Connects via `nmcli dev wifi connect`, then renames file to `/boot/wifi.txt.loaded` (success) or `/boot/wifi.txt.failed` (failure).

---

## 5. Direct Ethernet (`eth0`) Subnet Logic

On startup, `lbrelay` configures a dedicated static IPv4 NetworkManager profile named `LBBDirect` on `eth0`:
1. Validates `cfg.laser_ip` as an IPv4 address.
2. Computes the Pi's `eth0` IP in the same `/24` subnet as `laser_ip`:
   - If `laser_ip` ends in `.1`, sets `eth0` to `<a.b.c>.2/24`.
   - Otherwise, sets `eth0` to `<a.b.c>.1/24` (default `10.0.3.3` → Pi `eth0` = `10.0.3.1/24`).
3. **Subnet conflict guard:** If `wlan0` is connected and shares the same `/24` prefix (`a.b.c`), `EthConfigDirect` refuses to configure `eth0` and logs a user error.
4. Otherwise recreates `LBBDirect` via `nmcli c add type ethernet ifname eth0 con-name LBBDirect ip4 <ip>/24` and brings it up.

---

## 6. Inter-Process Status Files (`/mnt/lbproc`)

The four daemons share status through lock-guarded 2-line files on the `tmpfs` mount `/mnt/lbproc`:
- `wifi.status` / `wifi.lock`
- `relay.status` / `relay.lock`
- `relay_details.status` / `relay_details.lock`
- `pi.status` / `pi.lock` *(line 2 is JSON array of throttle messages)*

**Format:**
```text
<STATUS_ENUM_INT>    # 1 = none, 2 = ok, 3 = warn, 4 = error
<MESSAGE_OR_JSON>
```

### Official Web Dashboard Routes (`HTTP :80`)
| Route | Content |
|---|---|
| `GET /` | Minimal HTML table (`<meta http-equiv="refresh" content="15">`) displaying Network, Control Relay, Relay Info, and Raspberry Pi status plus log links |
| `GET /service_log/<service>` | Plain-text output of `journalctl -n 2000 -u "<service>"` |
| `GET /static/<filename>` | Static assets (`logo.svg`, `favicon.ico`) |
| `GET /favicon.ico` | Shortcut for `/static/favicon.ico` |

---

## 7. Official Appliance vs. `lbb-enhanced` Mapping

| Capability | Official Pi Appliance | `lbb-enhanced` (Rust) |
|---|---|---|
| TCP `:5005` Relay Protocol (`'L'`, `'P'`) | Single-threaded Python `select()` | **100% wire-compatible** async Tokio engine + passive DPI tap |
| Ruida UDP (`:50200` / `:40200`) | Hardcoded `eth0` direct link | Works on **any OS / interface / LAN / direct NIC** (configurable bind & target IP) |
| Discovery | `avahi-daemon` (`lightburnbridge.local`) + TCP `:5005` `'P'` | TCP `:5005` `'P'` + optional built-in cross-platform mDNS responder |
| Host Networking (`NetworkManager` / `wifi-connect`) | Takes over `eth0` & `wlan0`, captive AP | **Dropped** — host OS manages networking, making it truly cross-platform & Docker-friendly |
| Hardware Health (`vcgencmd`) | Pi-only throttle bits | Cross-platform host metrics (CPU/mem/temp/NIC) via `sysinfo` + optional Pi throttle collector on Linux ARM |
| Observability / Monitoring | None (2-line status files + `journalctl`) | **First-class**: Prometheus `/metrics`, OTLP push, Loki job events, embedded SQLite job history, turnkey Grafana dashboards |
| Web UI | Static HTML table refreshing every 15s | **Rich embedded SPA** (`rust-embed` + `axum` + WebSockets): live job toolpath canvas, real-time telemetry, job history, packet inspector, config UI |
| Camera (`TCP :5006`) | Unfinished/disabled OpenCV script | Post-v1 milestone (TCP `:5006` + browser MJPEG/WebRTC) |
