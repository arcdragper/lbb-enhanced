//! Hardware-free mock Ruida UDP controller (`lbb-sim`).
//!
//! Validates 2-byte big-endian checksums over swizzled payloads, unswizzles with
//! the configured magic byte, emits 1-byte swizzled ACKs (`0xC6` for `0x88`), and
//! responds to all allowlisted `0xDA 0x00` read-only memory queries with realistic
//! telemetry so `lbb-enhanced` can be developed and tested in CI without a live laser.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ruida_proto::{
    decode_u14, encode_u14, encode_u35, ReadOnlyRegister, SwizzleCodec, DEFAULT_MAGIC, TOKEN_ACK,
    TOKEN_CHECKSUM_FAIL,
};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tracing::{debug, info, warn};

/// Configurable simulated controller state.
#[derive(Debug, Clone)]
pub struct SimState {
    pub magic: u8,
    pub mainboard_version: String,
    pub card_id: u32,
    pub machine_status: u64,
    pub bed_range_x_um: u64,
    pub bed_range_y_um: u64,
    pub pos_x_um: i32,
    pub pos_y_um: i32,
    pub pos_z_um: i32,
    pub total_open_time_s: u64,
    pub total_work_time_s: u64,
    pub total_laser_time1_s: u64,
    pub total_laser_time2_s: u64,
    pub total_work_number: u64,
    pub previous_work_time_ms: u64,
    pub total_doc_number: u64,
    pub flash_total_bytes: u64,
    pub flash_free_bytes: u64,
    pub simulated_latency: Duration,
}

impl Default for SimState {
    fn default() -> Self {
        Self {
            magic: DEFAULT_MAGIC,
            mainboard_version: "LBB-SIM-RDC6442G".to_string(),
            card_id: 0x6500_6500,
            machine_status: 0, // 0x00 = idle/ready on RDLC-V8
            bed_range_x_um: 900_000,
            bed_range_y_um: 600_000,
            pos_x_um: 125_500,
            pos_y_um: 84_250,
            pos_z_um: 0,
            total_open_time_s: 36_420,
            total_work_time_s: 12_840,
            total_laser_time1_s: 7_325,
            total_laser_time2_s: 0,
            total_work_number: 142,
            previous_work_time_ms: 318_420,
            total_doc_number: 5,
            flash_total_bytes: 100_000_000,
            flash_free_bytes: 84_500_000,
            simulated_latency: Duration::ZERO,
        }
    }
}

/// Running handle for an in-process simulated Ruida UDP controller.
pub struct MockRuidaController {
    rx_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl MockRuidaController {
    /// Start the mock Ruida controller listening on `bind_addr` (e.g. `127.0.0.1:50200` or `:0`)
    /// and sending all replies to `reply_addr` (e.g. `127.0.0.1:40200`).
    pub async fn spawn(
        bind_addr: SocketAddr,
        reply_addr: SocketAddr,
        state: SimState,
    ) -> Result<Self> {
        let rx_sock = UdpSocket::bind(bind_addr).await?;
        let rx_addr = rx_sock.local_addr()?;
        let tx_sock = UdpSocket::bind("127.0.0.1:0").await?;
        let codec = SwizzleCodec::new(state.magic);
        let state = Arc::new(state);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        info!(%rx_addr, %reply_addr, magic = format_args!("0x{:02X}", codec.magic()), "lbb-sim mock Ruida controller started");

        let task = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    recv = rx_sock.recv_from(&mut buf) => {
                        let Ok((n, peer)) = recv else {
                            continue;
                        };
                        let raw = &buf[..n];
                        debug!(%peer, len = n, "lbb-sim received UDP datagram");

                        if !state.simulated_latency.is_zero() {
                            tokio::time::sleep(state.simulated_latency).await;
                        }

                        match codec.decode_udp_packet(raw) {
                            Ok(unswizzled) => {
                                // 1. Always send 1-byte swizzled ACK (0xCC -> 0xC6 for 0x88)
                                let ack = codec.encode_reply(&[TOKEN_ACK]);
                                if let Err(e) = tx_sock.send_to(&ack, reply_addr).await {
                                    warn!(error = %e, "lbb-sim failed to send ACK");
                                    continue;
                                }
                                // 2. If this is a 0xDA 0x00 memory read, send the 0xDA 0x01 reply
                                if unswizzled.len() == 4 && unswizzled[0] == 0xDA && unswizzled[1] == 0x00 {
                                    let addr = decode_u14([unswizzled[2], unswizzled[3]]);
                                    let reply_plain = build_da01_reply(&state, addr);
                                    let reply_wire = codec.encode_reply(&reply_plain);
                                    if let Err(e) = tx_sock.send_to(&reply_wire, reply_addr).await {
                                        warn!(error = %e, "lbb-sim failed to send 0xDA 0x01 reply");
                                    }
                                }
                            }
                            Err(e) => {
                                warn!(error = %e, "lbb-sim checksum/decode error; sending CHECKSUM_FAIL");
                                let nak = codec.encode_reply(&[TOKEN_CHECKSUM_FAIL]);
                                let _ = tx_sock.send_to(&nak, reply_addr).await;
                            }
                        }
                    }
                }
            }
            info!("lbb-sim stopped");
        });

        Ok(Self {
            rx_addr,
            shutdown_tx,
            task,
        })
    }

    pub const fn rx_addr(&self) -> SocketAddr {
        self.rx_addr
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.task.await;
    }
}

fn build_da01_reply(state: &SimState, addr: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.push(0xDA);
    out.push(0x01);
    out.extend_from_slice(&encode_u14(addr));

    match ReadOnlyRegister::from_address(addr) {
        Some(ReadOnlyRegister::MainboardVersion) => {
            out.extend_from_slice(state.mainboard_version.as_bytes());
            out.push(0);
        }
        Some(ReadOnlyRegister::CardId) => out.extend_from_slice(&encode_u35(u64::from(state.card_id))),
        Some(ReadOnlyRegister::MachineStatus) => {
            out.extend_from_slice(&encode_u35(state.machine_status));
        }
        Some(ReadOnlyRegister::BedRangeX) => out.extend_from_slice(&encode_u35(state.bed_range_x_um)),
        Some(ReadOnlyRegister::BedRangeY) => out.extend_from_slice(&encode_u35(state.bed_range_y_um)),
        Some(ReadOnlyRegister::PosX) => {
            out.extend_from_slice(&encode_u35(u64::from(state.pos_x_um as u32)));
        }
        Some(ReadOnlyRegister::PosY) => {
            out.extend_from_slice(&encode_u35(u64::from(state.pos_y_um as u32)));
        }
        Some(ReadOnlyRegister::PosZ) => {
            out.extend_from_slice(&encode_u35(u64::from(state.pos_z_um as u32)));
        }
        Some(ReadOnlyRegister::PosU) => out.extend_from_slice(&encode_u35(0)),
        Some(ReadOnlyRegister::TotalOpenTime) => {
            out.extend_from_slice(&encode_u35(state.total_open_time_s));
        }
        Some(ReadOnlyRegister::TotalWorkTime) => {
            out.extend_from_slice(&encode_u35(state.total_work_time_s));
        }
        Some(ReadOnlyRegister::TotalWorkNumber) => {
            out.extend_from_slice(&encode_u35(state.total_work_number));
        }
        Some(ReadOnlyRegister::TotalDocNumber) => {
            out.extend_from_slice(&encode_u35(state.total_doc_number));
        }
        Some(ReadOnlyRegister::FlashTotalSpace) => {
            out.extend_from_slice(&encode_u35(state.flash_total_bytes));
        }
        Some(ReadOnlyRegister::FlashFreeSpace) => {
            out.extend_from_slice(&encode_u35(state.flash_free_bytes));
        }
        Some(ReadOnlyRegister::PreviousWorkTime) => {
            out.extend_from_slice(&encode_u35(state.previous_work_time_ms));
        }
        Some(ReadOnlyRegister::TotalLaserWorkTime1) => {
            out.extend_from_slice(&encode_u35(state.total_laser_time1_s));
        }
        Some(ReadOnlyRegister::TotalLaserWorkTime2) => {
            out.extend_from_slice(&encode_u35(state.total_laser_time2_s));
        }
        Some(ReadOnlyRegister::TotalTravelX) => out.extend_from_slice(&encode_u35(420)),
        Some(ReadOnlyRegister::TotalTravelY) => out.extend_from_slice(&encode_u35(310)),
        None => out.extend_from_slice(&encode_u35(0)),
    }
    out
}
