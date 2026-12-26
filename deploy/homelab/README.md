# Integrating `lbb-enhanced` with `arcdragper/homelab`

Your homelab runs `victoria-metrics-k8s-stack` (VMSingle + VMAgent + VMAlert + Alertmanager → Discord `#alerts` + Grafana at `https://grafana.home.arcdrag.party`) alongside **Loki** (`uid: loki`) and **Grafana Alloy** on `k3s` (`192.168.6.156`).

## Option A: Run `lbb-enhanced` on Any Shop Device (LAN Scrape via `VMStaticScrape`)
1. Run `lbb-enhanced` bound to LAN:
   ```bash
   lbb-enhanced ui --host 192.168.5.153 --web-addr 0.0.0.0:8080 --interval-ms 1500
   ```
   *(Verify locally at `http://<host>:8080/metrics` and `http://<host>:8080/`.)*
2. Add `vmstaticscrape.yaml` (pointing `targets` at `<host>:8080`) and `vmrule-laser-alerts.yaml` into `homelab-k8s/monitoring/rules/` and let ArgoCD sync.
3. Import `deploy/grafana/lbb-enhanced-dashboard.json` in Grafana (`https://grafana.home.arcdrag.party` → Dashboards → Import).

## Option B: Run `lbb-enhanced` as a Lightweight Pod Inside `k3s`
Because your `k3s` node (`192.168.6.156`) is on the same home network as the bridge (`192.168.5.153`), running `lbb-enhanced ui --host 192.168.5.153 --web-addr 0.0.0.0:8080 --json-logs` inside `k3s` gives you:
- **Zero-config Loki events:** Grafana Alloy automatically ships structured JSON stdout logs (`{app="lbb-enhanced"}`) to Loki!
- **HTTPS UI:** Expose via Traefik wildcard TLS at `https://laser.home.arcdrag.party`.
- **Native metrics:** Scrape via `VMServiceScrape` (or `VMStaticScrape`).

## Optional Direct Push (Off-Cluster Hosts)
If you prefer pushing instead of scraping (e.g. across VLANs/firewalls), pass:
```bash
lbb-enhanced ui --host 192.168.5.153 \
  --vm-push-url http://<vm-endpoint>/api/v1/import/prometheus \
  --loki-url http://<loki-endpoint>/loki/api/v1/push
```
