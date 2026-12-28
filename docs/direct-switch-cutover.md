# Direct Wired Ethernet Cutover Guide (Zero Raspberry Pi Bridge)

This guide transitions `lbb-enhanced` from monitoring/proxying the Raspberry Pi LightBurn Bridge (`192.168.5.153`) to talking **directly to your Ruida `RDC6442G` over wired Ethernet**, retiring the Raspberry Pi completely.

## Architecture After Cutover

```text
LightBurn Desktop (Wi-Fi / LAN)
       │  TCP :5005  (LightBurn Bridge v1.0 protocol — reliable over Wi-Fi!)
       ▼
homelab k3s host 192.168.6.156 (lbb-enhanced pod, hostNetwork: true)
  ├── Native Rust BridgeServer (:5005) + passive .rd DPI + SafetyMode
  ├── DirectRuidaClient read-only UDP poller (yields via SessionGate)
  ├── Embedded React Web UI + WS (https://laser.home.arcdrag.party/)
  └── Prometheus /metrics -> VictoriaMetrics + Grafana + Discord alerts
       │  Wired Ethernet UDP :50200 (TX) / :40200 (RX)
       ▼
   LAN Switch ──▶ Ruida RDC6442G (Static IP 192.168.6.154)
```

---

## Why `192.168.6.154` (and NOT `192.168.5.x`)?

Your homelab LAN is `192.168.4.0/22` (`255.255.252.0`, gateway `192.168.4.1`), and the k3s host is `192.168.6.156`.

Many Ruida `RDC6442G` panels (`RDLC-V8.01.68`) hardcode a `/24` (`255.255.255.0`) subnet mask internally (only IP + Gateway are editable on the HMI).
- Putting the Ruida at **`192.168.6.154`** places it inside the exact same `/24` (`192.168.6.0/24`) as your k3s host (`192.168.6.156`).
- That guarantees direct Layer-2 ARP switching between the Ruida and `192.168.6.156` with **zero router hops** and zero subnet mask mismatch!
- Host check verified: `192.168.6.154` is unused, `ufw` is disabled (`ENABLED=no`), and host ports `5005/tcp`, `40200/udp`, and `8080/tcp` are all free.

---

## Step-by-Step Safe Cutover

### Step 1: Reserve the Static IP in eero
1. In the **eero** app → **Settings → Network settings → Reservations & port forwarding**, reserve **`192.168.6.154`** (or any unused `192.168.6.x` IP) so DHCP never assigns it to another device.

### Step 2: Configure the Ruida Front Panel & Plug In Ethernet
1. On the Ruida `RDC6442G` HMI panel:
   - Press **`Z/U`** → **`IP config+`** → **`Enter`**.
   - Set **IP Address**: `192.168.006.154`
   - Set **Gateway**: `192.168.004.001` (if the HMI requires the gateway in the same `/24`, `192.168.006.001` works too because `192.168.6.156` is local L2).
   - Press **`Enter`** to save, then power-cycle the Ruida controller.
2. Disconnect the Ethernet cable from the Raspberry Pi Bridge and plug the laser's Ethernet cable into your wired LAN switch.

### Step 3: Verify Read-Only Direct UDP Connectivity First
Before flipping k3s or LightBurn Desktop, verify strictly read-only UDP queries from the Windows machine or k3s host (sends **only** `0xDA 0x00` read opcodes):

```powershell
# From Windows (or run inside k3s):
lbb-enhanced inspect-laser --direct --host 192.168.6.154 --minimal
```

Expected output:
- `Mainboard Version [0x02FF] = RDLC-V8.01.68`
- `Card ID           [0x057E] = 0x65106510`
- `Machine Status    [0x0200] = idle/ready ...`

### Step 4: Switch `lbb-enhanced` k3s Deployment to Direct Mode (Read-Only First!)
Edit `homelab-k8s/apps/lbb-enhanced/deployment.yaml` in `arcdragper/homelab`:
1. Add under `spec.template.spec`:
   ```yaml
   hostNetwork: true
   dnsPolicy: ClusterFirstWithHostNet
   ```
2. Replace `LBB_BRIDGE_HOST` / `LBB_BRIDGE_PORT` with:
   ```yaml
   - name: LBB_LASER_IP
     value: "192.168.6.154"
   - name: LBB_LASER_TX_PORT
     value: "50200"
   - name: LBB_LASER_RX_PORT
     value: "40200"
   ```
3. Keep `LBB_PROXY_LISTEN: "0.0.0.0:5005"` and **`LBB_PROXY_MODE: "read-only"`** for the first check!
4. Commit & push to `homelab` (ArgoCD syncs automatically).
5. Confirm:
   - `https://laser.home.arcdrag.party/` shows badge **`DIRECT UDP · READ-ONLY`**, `LASER ONLINE`, `Ruida 192.168.6.154:50200 (direct UDP) (v1.0 (native))`, and live head coordinates.
   - `https://grafana.home.arcdrag.party/` continues showing live laser metrics.
   - Zero-laser probe against k3s succeeds: `lbb-enhanced probe --host 192.168.6.156` → `LightBurn Bridge v1.0`.

### Step 5: Enable Native Bridge Passthrough & Point LightBurn Desktop to `192.168.6.156`
Once Step 4 is verified green:
1. Change `LBB_PROXY_MODE` in `deployment.yaml` from `"read-only"` to **`"passthrough"`** and push.
   - The UI badge updates to **`DIRECT BRIDGE · PASSTHROUGH`**.
2. In **LightBurn Desktop** → **Devices** → edit your Ruida device → change the **LightBurn Bridge IP** from `192.168.5.153` to **`192.168.6.156`**.
3. Test safely in order:
   - Click **Get Position** in LightBurn (read-only) — verify `LIGHTBURN ACTIVE` badge flashes in the Web UI and position matches!
   - Run a **Frame** (no laser fire) with lid/safety verified.
   - Run a low-power test job — verify the `.rd` toolpath renders live on the Web UI bed canvas and `Previous Job Duration` / `Total Jobs` / Grafana update immediately upon completion!
4. Power off and retire the Raspberry Pi LightBurn Bridge!
