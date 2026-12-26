//! Configuration and safety mode definitions for `bridge-core`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use lbb_proto::{
    DEFAULT_BRIDGE_PORT, DEFAULT_LASER_RX_PORT, DEFAULT_LASER_TIMEOUT, DEFAULT_LASER_TX_PORT,
};
use ruida_proto::DEFAULT_MAGIC;
use serde::{Deserialize, Serialize};

/// Controls what Ruida commands the bridge will permit toward the physical laser controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SafetyMode {
    /// **Safe default:** Allows only `'P'` bridge probes and strictly verified read-only
    /// Ruida memory queries (`0xDA 0x00` / `0xCE`). Blocks any motion, memory write,
    /// file upload, or laser-firing packet before it can ever leave the bridge over UDP.
    #[default]
    ReadOnly,

    /// Full transparent LightBurn Bridge relay (with passive DPI event tapping).
    /// Only enable after validating bridge behavior against `lbb-sim` and read-only checks.
    Passthrough,
}

/// Cross-platform configuration for a single LightBurn Bridge relay instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BridgeConfig {
    /// Local TCP address/port to listen for LightBurn Desktop connections (`0.0.0.0:5005`).
    pub listen_addr: SocketAddr,
    /// Target Ruida controller IP address (e.g. `10.0.3.3` or LAN IP).
    pub laser_ip: IpAddr,
    /// Target Ruida UDP command port (default `50200`).
    pub laser_tx_port: u16,
    /// Local UDP port bound to receive Ruida replies (default `40200`).
    pub laser_rx_port: u16,
    /// Local IP address to bind the UDP sockets to (default `0.0.0.0`).
    pub local_udp_bind_ip: IpAddr,
    /// Ruida controller swizzle magic byte used for passive DPI & safety inspection (default `0x88`).
    pub ruida_magic: u8,
    /// Timeout waiting for a Ruida ACK/reply before tearing down a stalled session (default `6` s).
    pub ack_timeout_secs: u64,
    /// Safety gate mode (defaults to [`SafetyMode::ReadOnly`]).
    pub safety_mode: SafetyMode,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            listen_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_BRIDGE_PORT),
            laser_ip: IpAddr::V4(Ipv4Addr::new(10, 0, 3, 3)),
            laser_tx_port: DEFAULT_LASER_TX_PORT,
            laser_rx_port: DEFAULT_LASER_RX_PORT,
            local_udp_bind_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            ruida_magic: DEFAULT_MAGIC,
            ack_timeout_secs: DEFAULT_LASER_TIMEOUT.as_secs(),
            safety_mode: SafetyMode::ReadOnly,
        }
    }
}

impl BridgeConfig {
    pub fn laser_tx_addr(&self) -> SocketAddr {
        SocketAddr::new(self.laser_ip, self.laser_tx_port)
    }

    pub fn local_rx_bind_addr(&self) -> SocketAddr {
        SocketAddr::new(self.local_udp_bind_ip, self.laser_rx_port)
    }

    pub fn local_tx_bind_addr(&self) -> SocketAddr {
        SocketAddr::new(self.local_udp_bind_ip, 0)
    }

    pub fn ack_timeout(&self) -> Duration {
        Duration::from_secs(self.ack_timeout_secs)
    }
}
