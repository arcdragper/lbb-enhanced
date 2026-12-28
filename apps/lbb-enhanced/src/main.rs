//! `lbb-enhanced` CLI & daemon entrypoint.
//!
//! Safety-first design:
//! - `probe` sends ONLY a `'P'` ping frame to the bridge TCP port (`5005`) and never sends UDP to the laser.
//! - `inspect-laser` uses compile-time-enforced `ReadOnlyPacket` (`0xDA 0x00` read queries only)
//!   and supports `--dry-run` to inspect exact wire bytes before sending anything.
//! - `serve` defaults to `read-only` safety mode until explicitly switched to `passthrough`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use bridge_core::client::hex_bytes;
use bridge_core::{
    BridgeConfig, BridgeServer, DirectRuidaClient, ReadOnlyBridgeClient, SafetyMode,
};
use clap::{Parser, Subcommand, ValueEnum};
use lbb_proto::{BridgeFrame, DEFAULT_BRIDGE_PORT, DEFAULT_LASER_RX_PORT, DEFAULT_LASER_TX_PORT};
use lbb_sim::{MockRuidaController, SimState};
use ruida_proto::{ReadOnlyPacket, ReadOnlyRegister, SwizzleCodec, DEFAULT_MAGIC};
use tokio::sync::watch;
use tracing::info;
use tracing_subscriber::EnvFilter;
use web_server::{run_web_server, TelemetryBackend, WebServerConfig};

#[derive(Debug, Parser)]
#[command(
    name = "lbb-enhanced",
    version,
    about = "Cross-platform Rust LightBurn Bridge with first-class Grafana observability and rich UI"
)]
struct Cli {
    /// Increase log verbosity (e.g. `debug`, `info`, `warn`).
    #[arg(long, global = true, env = "LBB_LOG_LEVEL", default_value = "info")]
    log_level: String,

    /// Emit structured JSON logs to stdout (recommended for k3s / Grafana Alloy -> Loki).
    #[arg(long, global = true, env = "LBB_JSON_LOGS")]
    json_logs: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSafetyMode {
    ReadOnly,
    Passthrough,
}

impl From<CliSafetyMode> for SafetyMode {
    fn from(m: CliSafetyMode) -> Self {
        match m {
            CliSafetyMode::ReadOnly => SafetyMode::ReadOnly,
            CliSafetyMode::Passthrough => SafetyMode::Passthrough,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Safe zero-laser probe: sends ONLY a 'P' discovery/version ping to the bridge TCP port.
    Probe {
        /// Bridge hostname or IPv4 address (e.g. 192.168.5.153).
        #[arg(long)]
        host: IpAddr,
        /// Bridge TCP relay port.
        #[arg(long, default_value_t = DEFAULT_BRIDGE_PORT)]
        port: u16,
        /// Timeout in seconds.
        #[arg(long, default_value_t = 3)]
        timeout_secs: u64,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Strictly read-only Ruida controller telemetry query (0xDA 0x00 reads only),
    /// either via an upstream TCP :5005 bridge or directly over wired Ethernet UDP (`--direct`).
    InspectLaser {
        /// Bridge IPv4 address (e.g. 192.168.5.153) or Ruida IPv4 address when `--direct` is set.
        #[arg(long)]
        host: IpAddr,
        /// Bridge TCP relay port (ignored when `--direct` is set).
        #[arg(long, default_value_t = DEFAULT_BRIDGE_PORT)]
        port: u16,
        /// Talk directly to the Ruida controller over wired Ethernet UDP (:50200 / :40200)
        /// instead of going through an upstream LightBurn Bridge.
        #[arg(long)]
        direct: bool,
        /// Ruida UDP destination port when `--direct` is set (default: 50200).
        #[arg(long, default_value_t = DEFAULT_LASER_TX_PORT)]
        tx_port: u16,
        /// Local UDP listen port for Ruida replies when `--direct` is set (default: 40200).
        #[arg(long, default_value_t = DEFAULT_LASER_RX_PORT)]
        rx_port: u16,
        /// Local IP to bind the UDP reply socket on when `--direct` is set (default: 0.0.0.0).
        #[arg(long, default_value_t = IpAddr::V4(Ipv4Addr::UNSPECIFIED))]
        local_bind_ip: IpAddr,
        /// Ruida swizzle magic byte in hex (default: 0x88 for RDC644XG).
        #[arg(long, default_value = "0x88", value_parser = parse_hex_u8)]
        magic: u8,
        /// Query only the 3 minimal identity+status registers (MainboardVersion, CardId, MachineStatus).
        #[arg(long)]
        minimal: bool,
        /// Print exact unswizzled, swizzled+checksummed, and TCP-framed bytes WITHOUT sending anything.
        #[arg(long)]
        dry_run: bool,
        /// Include raw hex bytes alongside decoded values.
        #[arg(long)]
        raw: bool,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
        /// Per-operation timeout in seconds.
        #[arg(long, default_value_t = 4)]
        timeout_secs: u64,
    },

    /// Run the hardware-free simulated Ruida UDP controller (`lbb-sim`) for safe local testing.
    Sim {
        /// Local UDP address to receive Ruida commands on.
        #[arg(long, default_value_t = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DEFAULT_LASER_TX_PORT))]
        rx_addr: SocketAddr,
        /// Local UDP address to send Ruida replies to.
        #[arg(long, default_value_t = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DEFAULT_LASER_RX_PORT))]
        reply_addr: SocketAddr,
        /// Ruida swizzle magic byte in hex (default: 0x88).
        #[arg(long, default_value = "0x88", value_parser = parse_hex_u8)]
        magic: u8,
    },

    /// Launch the embedded rich Web UI, Prometheus `/metrics`, and optional LightBurn Bridge/Proxy.
    ///
    /// Supports two backends:
    /// - Direct wired Ethernet (`--laser-ip` / `LBB_LASER_IP`): talks directly to the Ruida over UDP
    ///   (`:50200` / `:40200`) and runs the native Rust LightBurn Bridge on `--proxy-listen` (no Pi needed!).
    /// - Upstream Pi Bridge (`--host` / `LBB_BRIDGE_HOST`): monitors/proxies an existing TCP `:5005` bridge.
    Ui {
        /// Direct wired Ruida controller IPv4 address (e.g. 192.168.6.154). Enables native zero-Pi bridge mode!
        #[arg(long, env = "LBB_LASER_IP")]
        laser_ip: Option<IpAddr>,
        /// Ruida UDP destination port in direct mode (default: 50200).
        #[arg(long, env = "LBB_LASER_TX_PORT", default_value_t = DEFAULT_LASER_TX_PORT)]
        laser_tx_port: u16,
        /// Local UDP port for Ruida replies in direct mode (default: 40200).
        #[arg(long, env = "LBB_LASER_RX_PORT", default_value_t = DEFAULT_LASER_RX_PORT)]
        laser_rx_port: u16,
        /// Local IP to bind the UDP reply socket in direct mode (default: 0.0.0.0).
        #[arg(long, env = "LBB_LOCAL_UDP_BIND_IP", default_value_t = IpAddr::V4(Ipv4Addr::UNSPECIFIED))]
        local_udp_bind_ip: IpAddr,
        /// Upstream LightBurn Bridge IPv4 address (e.g. 192.168.5.153) when not using `--laser-ip`.
        #[arg(long, env = "LBB_BRIDGE_HOST")]
        host: Option<IpAddr>,
        /// Upstream Bridge TCP relay port.
        #[arg(long, env = "LBB_BRIDGE_PORT", default_value_t = DEFAULT_BRIDGE_PORT)]
        port: u16,
        /// Local HTTP address for the embedded Web UI (e.g. 127.0.0.1:8080 or 0.0.0.0:8080).
        #[arg(long, env = "LBB_WEB_ADDR", default_value = "127.0.0.1:8080")]
        web_addr: SocketAddr,
        /// Ruida swizzle magic byte in hex (default: 0x88 for RDC644XG).
        #[arg(long, env = "LBB_RUIDA_MAGIC", default_value = "0x88", value_parser = parse_hex_u8)]
        magic: u8,
        /// Read-only polling interval in milliseconds when laser is online (minimum 300 ms).
        #[arg(long, env = "LBB_POLL_INTERVAL_MS", default_value_t = 2000)]
        interval_ms: u64,
        /// Backoff interval in milliseconds when laser is powered off / unreachable.
        #[arg(long, env = "LBB_OFFLINE_INTERVAL_MS", default_value_t = 15000)]
        offline_interval_ms: u64,
        /// Start with automatic polling paused (manual refresh only).
        #[arg(long, env = "LBB_START_PAUSED")]
        paused: bool,
        /// Optional Loki push URL (e.g. http://loki-gateway.monitoring.svc.cluster.local/loki/api/v1/push).
        #[arg(long, env = "LBB_LOKI_PUSH_URL")]
        loki_url: Option<String>,
        /// Optional VictoriaMetrics Prometheus import URL (e.g. http://.../api/v1/import/prometheus).
        #[arg(long, env = "LBB_VM_PUSH_URL")]
        vm_push_url: Option<String>,
        /// Optional TCP address (e.g. 0.0.0.0:5005) to accept LightBurn Desktop connections + passive .rd DPI.
        #[arg(long, env = "LBB_PROXY_LISTEN")]
        proxy_listen: Option<SocketAddr>,
        /// Safety mode for the TCP `:5005` bridge/proxy (`read-only` default, or `passthrough` for live LightBurn jobs).
        #[arg(long, env = "LBB_PROXY_MODE", value_enum, default_value_t = CliSafetyMode::ReadOnly)]
        proxy_mode: CliSafetyMode,
    },

    /// Run the lbb-enhanced bridge server (defaults to read-only safety mode).
    Serve {
        /// Optional TOML config file path.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Override target Ruida controller IP.
        #[arg(long)]
        laser_ip: Option<IpAddr>,
        /// Override bridge TCP listen address.
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// Safety mode: `read-only` (default) blocks all non-read opcodes; `passthrough` relays all traffic.
        #[arg(long, value_enum)]
        mode: Option<CliSafetyMode>,
    },
}

fn parse_hex_u8(s: &str) -> Result<u8, String> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u8::from_str_radix(hex, 16).map_err(|e| format!("invalid hex byte '{s}': {e}"))
    } else {
        trimmed
            .parse::<u8>()
            .map_err(|e| format!("invalid byte '{s}': {e}"))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(&cli.log_level));
    if cli.json_logs {
        tracing_subscriber::fmt().with_env_filter(filter).json().init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }

    match cli.command {
        Commands::Probe {
            host,
            port,
            timeout_secs,
            json,
        } => {
            let target = SocketAddr::new(host, port);
            let client = ReadOnlyBridgeClient::new(target, Duration::from_secs(timeout_secs));
            let report = client.probe().await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("Bridge Probe OK (0 bytes sent to laser)");
                println!("  Target:   {}", report.target);
                println!("  Protocol: LightBurn Bridge v{}", report.version);
                println!("  RTT:      {:.2} ms", report.rtt_ms);
            }
        }

        Commands::InspectLaser {
            host,
            port,
            direct,
            tx_port,
            rx_port,
            local_bind_ip,
            magic,
            minimal,
            dry_run,
            raw,
            json,
            timeout_secs,
        } => {
            let codec = SwizzleCodec::new(magic);
            let regs = if minimal {
                ReadOnlyRegister::MINIMAL_SET
            } else {
                ReadOnlyRegister::DEFAULT_INSPECT_SET
            };

            if dry_run {
                let target_desc = if direct {
                    format!("{host}:{tx_port} (direct UDP, reply :{rx_port})")
                } else {
                    format!("{host}:{port} (upstream bridge TCP)")
                };
                println!(
                    "DRY RUN — no packets sent. Target: {target_desc}, magic: 0x{magic:02X} (expected ACK byte: 0x{:02X})",
                    codec.ack_wire_byte()
                );
                for &reg in regs {
                    let pkt = ReadOnlyPacket::read_register(&codec, reg);
                    if direct {
                        println!(
                            "  {:22} [0x{:04X}]  plain=[{}]  udp=[{}]",
                            reg.label(),
                            reg.address(),
                            hex_bytes(pkt.unswizzled()),
                            hex_bytes(pkt.udp_wire_bytes()),
                        );
                    } else {
                        let tcp_frame =
                            BridgeFrame::laser(pkt.udp_wire_bytes().to_vec())?.encode()?;
                        println!(
                            "  {:22} [0x{:04X}]  plain=[{}]  udp=[{}]  tcp=[{}]",
                            reg.label(),
                            reg.address(),
                            hex_bytes(pkt.unswizzled()),
                            hex_bytes(pkt.udp_wire_bytes()),
                            hex_bytes(&tcp_frame),
                        );
                    }
                }
                return Ok(());
            }

            let timeout = Duration::from_secs(timeout_secs);
            let (target_label, outcomes) = if direct {
                let client =
                    DirectRuidaClient::new(host, tx_port, rx_port, local_bind_ip, timeout);
                (
                    format!("{host}:{tx_port} (direct UDP)"),
                    client.query_registers(&codec, regs).await?,
                )
            } else {
                let target = SocketAddr::new(host, port);
                let client = ReadOnlyBridgeClient::new(target, timeout);
                (
                    target.to_string(),
                    client.query_registers(&codec, regs).await?,
                )
            };

            if json {
                println!("{}", serde_json::to_string_pretty(&outcomes)?);
            } else {
                println!(
                    "Read-Only Laser Inspection via {target_label} (magic=0x{magic:02X}, expected ACK=0x{:02X}):",
                    codec.ack_wire_byte()
                );
                for o in &outcomes {
                    let val_str = match (&o.value, &o.parse_error) {
                        (Some(v), _) => v.to_string(),
                        (None, Some(err)) => format!("<parse error: {err}>"),
                        (None, None) => "<no reply>".to_string(),
                    };
                    println!(
                        "  {:22} [0x{:04X}] = {:34} ({:.2} ms)",
                        o.register.label(),
                        o.address,
                        val_str,
                        o.rtt_ms
                    );
                    if raw {
                        println!(
                            "      ack={:?} (expected={})  wire=[{}]  plain=[{}]",
                            o.ack_wire_byte.map(|b| format!("0x{b:02X}")),
                            o.ack_matched_expected,
                            o.raw_reply_hex,
                            o.unswizzled_reply_hex
                        );
                    }
                }
            }
        }

        Commands::Sim {
            rx_addr,
            reply_addr,
            magic,
        } => {
            let state = SimState {
                magic,
                ..Default::default()
            };
            let sim = MockRuidaController::spawn(rx_addr, reply_addr, state).await?;
            info!(rx = %sim.rx_addr(), %reply_addr, "press Ctrl+C to stop lbb-sim");
            tokio::signal::ctrl_c().await?;
            sim.shutdown().await;
        }

        Commands::Ui {
            laser_ip,
            laser_tx_port,
            laser_rx_port,
            local_udp_bind_ip,
            host,
            port,
            web_addr,
            magic,
            interval_ms,
            offline_interval_ms,
            paused,
            loki_url,
            vm_push_url,
            proxy_listen,
            proxy_mode,
        } => {
            let backend = if let Some(ip) = laser_ip {
                TelemetryBackend::DirectRuida {
                    laser_ip: ip,
                    tx_port: laser_tx_port,
                    rx_port: laser_rx_port,
                    local_udp_bind_ip,
                }
            } else if let Some(bridge_host) = host {
                TelemetryBackend::UpstreamBridge {
                    target: SocketAddr::new(bridge_host, port),
                }
            } else {
                anyhow::bail!(
                    "must provide either --laser-ip / LBB_LASER_IP (direct wired Ethernet) \
                     or --host / LBB_BRIDGE_HOST (upstream LightBurn Bridge)"
                );
            };

            let cfg = WebServerConfig {
                web_listen_addr: web_addr,
                backend,
                ruida_magic: magic,
                poll_interval_ms: interval_ms.clamp(300, 60_000),
                offline_interval_ms: offline_interval_ms.clamp(2000, 300_000),
                io_timeout_ms: 3000,
                start_paused: paused,
                loki_push_url: loki_url,
                vm_import_url: vm_push_url,
                proxy_listen_addr: proxy_listen,
                proxy_safety_mode: proxy_mode.into(),
            };

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                let _ = shutdown_tx.send(true);
            });

            run_web_server(cfg, shutdown_rx, None).await?;
        }

        Commands::Serve {
            config,
            laser_ip,
            listen,
            mode,
        } => {
            let mut cfg = if let Some(path) = config {
                let raw = std::fs::read_to_string(&path)
                    .with_context(|| format!("failed to read config {}", path.display()))?;
                toml::from_str::<BridgeConfig>(&raw)
                    .with_context(|| format!("failed to parse TOML config {}", path.display()))?
            } else {
                BridgeConfig::default()
            };

            if let Some(ip) = laser_ip {
                cfg.laser_ip = ip;
            }
            if let Some(addr) = listen {
                cfg.listen_addr = addr;
            }
            if let Some(m) = mode {
                cfg.safety_mode = m.into();
            }

            let server = BridgeServer::new(cfg);
            let event_rx = server.subscribe_events();
            tokio::spawn(telemetry::run_event_logger(event_rx));

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                let _ = shutdown_tx.send(true);
            });

            server.run(shutdown_rx, None).await?;
        }
    }

    let _ = DEFAULT_MAGIC;
    Ok(())
}
