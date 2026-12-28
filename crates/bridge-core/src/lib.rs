//! Core cross-platform LightBurn Bridge relay engine, safety modes, event bus,
//! and strictly read-only inspection client.

pub mod client;
pub mod config;
pub mod direct_client;
pub mod events;
pub mod proxy;
pub mod server;

pub use client::{BridgeProbeReport, QueryOutcome, ReadOnlyBridgeClient};
pub use config::{BridgeConfig, SafetyMode};
pub use direct_client::DirectRuidaClient;
pub use events::BridgeEvent;
pub use proxy::{ProxyConfig, SessionGate, TcpBridgeProxy};
pub use server::BridgeServer;
