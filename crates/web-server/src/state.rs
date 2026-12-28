//! Shared telemetry state, rolling ring buffers, and WebSocket message schemas.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use bridge_core::{BridgeProbeReport, QueryOutcome, SessionGate};
use chrono::{DateTime, Utc};
use ruida_proto::{JobPreview, JobStatus, MachineStatusBits, ReadOnlyRegister, RegisterValue};
use serde::{Deserialize, Serialize};
use telemetry::{LaserMetricSample, LokiEvent, TelemetryPusher};
use tokio::sync::{broadcast, Notify, RwLock};

use crate::TelemetryBackend;

pub const MAX_RTT_SAMPLES: usize = 120;
pub const MAX_TRAIL_POINTS: usize = 80;
pub const MAX_EVENTS: usize = 80;
pub const MAX_RECENT_JOBS: usize = 20;

pub struct AppState {
    pub backend: TelemetryBackend,
    pub ruida_magic: u8,
    pub io_timeout: Duration,
    pub offline_interval: Duration,
    pub snapshot: RwLock<TelemetrySnapshot>,
    pub ws_tx: broadcast::Sender<WsMessage>,
    pub refresh_notify: Notify,
    pub pusher: TelemetryPusher,
    pub gate: Arc<SessionGate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Connecting,
    Connected,
    Paused,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RttSample {
    pub ts: DateTime<Utc>,
    pub avg_rtt_ms: f64,
    pub max_rtt_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrailPoint {
    pub ts: DateTime<Utc>,
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEvent {
    pub ts: DateTime<Utc>,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRow {
    pub id: String,
    pub label: String,
    pub address_hex: String,
    pub display_value: String,
    pub ack_hex: Option<String>,
    pub ack_ok: bool,
    pub wire_hex: String,
    pub plain_hex: String,
    pub rtt_ms: f64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaserTelemetry {
    pub mainboard_version: Option<String>,
    pub card_id_hex: Option<String>,
    pub machine_status: Option<MachineStatusBits>,
    pub bed_x_mm: Option<f64>,
    pub bed_y_mm: Option<f64>,
    pub pos_x_mm: Option<f64>,
    pub pos_y_mm: Option<f64>,
    pub pos_z_mm: Option<f64>,
    pub total_open_time_s: Option<u64>,
    pub total_work_time_s: Option<u64>,
    pub tube1_firing_time_s: Option<u64>,
    pub total_work_count: Option<u64>,
    pub previous_job_time_ms: Option<u64>,
    pub stored_files: Option<u64>,
    pub flash_total_bytes: Option<u64>,
    pub flash_free_bytes: Option<u64>,
    pub total_travel_x_m: Option<u64>,
    pub total_travel_y_m: Option<u64>,
}

impl Default for LaserTelemetry {
    fn default() -> Self {
        Self {
            mainboard_version: None,
            card_id_hex: None,
            machine_status: None,
            bed_x_mm: None,
            bed_y_mm: None,
            pos_x_mm: None,
            pos_y_mm: None,
            pos_z_mm: None,
            total_open_time_s: None,
            total_work_time_s: None,
            tube1_firing_time_s: None,
            total_work_count: None,
            previous_job_time_ms: None,
            stored_files: None,
            flash_total_bytes: None,
            flash_free_bytes: None,
            total_travel_x_m: None,
            total_travel_y_m: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub safety_mode: String,
    pub bridge_target: String,
    pub proxy_listen: Option<String>,
    pub lightburn_client_active: bool,
    pub lightburn_client_peer: Option<String>,
    pub bridge_version: Option<String>,
    pub bridge_reachable: bool,
    pub laser_up: bool,
    pub ruida_magic_hex: String,
    pub connection_status: ConnectionStatus,
    pub last_error: Option<String>,
    pub polling_paused: bool,
    pub poll_interval_ms: u64,
    pub poll_count: u64,
    pub poll_errors: u64,
    pub dpi_jobs_completed: u64,
    pub dpi_jobs_aborted: u64,
    pub dpi_bytes_total: u64,
    pub dpi_cut_distance_mm_total: f64,
    pub last_updated: Option<DateTime<Utc>>,
    pub last_probe: Option<BridgeProbeReport>,
    pub laser: LaserTelemetry,
    pub active_job: Option<JobPreview>,
    pub recent_jobs: VecDeque<JobPreview>,
    pub registers: Vec<RegisterRow>,
    pub rtt_history: VecDeque<RttSample>,
    pub head_trail: VecDeque<TrailPoint>,
    pub events: VecDeque<ActivityEvent>,
}

impl TelemetrySnapshot {
    pub fn new(
        bridge_target: String,
        ruida_magic: u8,
        poll_interval_ms: u64,
        start_paused: bool,
    ) -> Self {
        let mut s = Self {
            safety_mode: "read-only".to_string(),
            bridge_target: bridge_target.clone(),
            proxy_listen: None,
            lightburn_client_active: false,
            lightburn_client_peer: None,
            bridge_version: None,
            bridge_reachable: false,
            laser_up: false,
            ruida_magic_hex: format!("0x{ruida_magic:02X}"),
            connection_status: if start_paused {
                ConnectionStatus::Paused
            } else {
                ConnectionStatus::Connecting
            },
            last_error: None,
            polling_paused: start_paused,
            poll_interval_ms,
            poll_count: 0,
            poll_errors: 0,
            dpi_jobs_completed: 0,
            dpi_jobs_aborted: 0,
            dpi_bytes_total: 0,
            dpi_cut_distance_mm_total: 0.0,
            last_updated: None,
            last_probe: None,
            laser: LaserTelemetry::default(),
            active_job: None,
            recent_jobs: VecDeque::with_capacity(MAX_RECENT_JOBS),
            registers: Vec::new(),
            rtt_history: VecDeque::with_capacity(MAX_RTT_SAMPLES),
            head_trail: VecDeque::with_capacity(MAX_TRAIL_POINTS),
            events: VecDeque::with_capacity(MAX_EVENTS),
        };
        s.push_event(
            "info",
            format!(
                "Initialized READ-ONLY monitor targeting {bridge_target} (magic 0x{ruida_magic:02X})"
            ),
        );
        s
    }

    pub fn record_finished_job(&mut self, job: JobPreview) {
        self.active_job = None;
        match job.status {
            JobStatus::Completed => self.dpi_jobs_completed += 1,
            JobStatus::Aborted => self.dpi_jobs_aborted += 1,
            JobStatus::Uploading => {}
        }
        self.dpi_bytes_total += job.bytes_transferred;
        self.dpi_cut_distance_mm_total += job.cut_distance_mm;
        if self.recent_jobs.len() >= MAX_RECENT_JOBS {
            self.recent_jobs.pop_back();
        }
        self.recent_jobs.push_front(job);
    }

    pub fn push_event(&mut self, level: &str, message: impl Into<String>) {
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_back();
        }
        self.events.push_front(ActivityEvent {
            ts: Utc::now(),
            level: level.to_string(),
            message: message.into(),
        });
    }

    /// Apply register query outcomes. Returns `(emitted_events, job_just_finished)` so
    /// the poller can immediately schedule a full 18-register refresh right after a job ends.
    pub fn apply_outcomes(&mut self, outcomes: &[QueryOutcome]) -> (Vec<LokiEvent>, bool) {
        let now = Utc::now();
        let prev_status_raw = self.laser.machine_status.as_ref().map(|m| m.raw);
        let prev_running = self
            .laser
            .machine_status
            .as_ref()
            .map(|m| m.job_running)
            .unwrap_or(false);
        let prev_work_count = self.laser.total_work_count;
        let mut emitted = Vec::new();
        let mut job_just_finished = false;

        let mut rtt_sum = 0.0;
        let mut rtt_max = 0.0f64;

        for o in outcomes {
            rtt_sum += o.rtt_ms;
            rtt_max = rtt_max.max(o.rtt_ms);

            if let Some(val) = &o.value {
                match (o.register, val) {
                    (ReadOnlyRegister::MainboardVersion, RegisterValue::Text(t)) => {
                        self.laser.mainboard_version = Some(t.clone());
                    }
                    (ReadOnlyRegister::CardId, RegisterValue::CardId(id)) => {
                        self.laser.card_id_hex = Some(format!("0x{id:08X}"));
                    }
                    (ReadOnlyRegister::MachineStatus, RegisterValue::MachineStatus(ms)) => {
                        if let Some(prev) = prev_status_raw {
                            if prev != ms.raw {
                                let msg = format!(
                                    "Machine state changed: 0x{prev:08X} -> {} (0x{:08X})",
                                    ms.state_hint, ms.raw
                                );
                                self.push_event("info", msg.clone());
                                emitted.push(self.make_loki_event(
                                    "info",
                                    "machine_state_changed",
                                    msg,
                                    Some(serde_json::json!({
                                        "prev_raw": prev,
                                        "new_raw": ms.raw,
                                        "state_hint": ms.state_hint,
                                        "running": ms.job_running,
                                        "paused": ms.is_paused,
                                        "moving": ms.is_moving,
                                    })),
                                ));
                            }
                        }
                        if prev_running && !ms.job_running {
                            job_just_finished = true;
                        }
                        self.laser.machine_status = Some(ms.clone());
                    }
                    (ReadOnlyRegister::BedRangeX, RegisterValue::Millimeters(mm)) => {
                        self.laser.bed_x_mm = Some(*mm);
                    }
                    (ReadOnlyRegister::BedRangeY, RegisterValue::Millimeters(mm)) => {
                        self.laser.bed_y_mm = Some(*mm);
                    }
                    (ReadOnlyRegister::PosX, RegisterValue::Millimeters(mm)) => {
                        self.laser.pos_x_mm = Some(*mm);
                    }
                    (ReadOnlyRegister::PosY, RegisterValue::Millimeters(mm)) => {
                        self.laser.pos_y_mm = Some(*mm);
                    }
                    (ReadOnlyRegister::PosZ, RegisterValue::Millimeters(mm)) => {
                        self.laser.pos_z_mm = Some(*mm);
                    }
                    (ReadOnlyRegister::TotalOpenTime, RegisterValue::DurationSecs(s)) => {
                        self.laser.total_open_time_s = Some(*s);
                    }
                    (ReadOnlyRegister::TotalWorkTime, RegisterValue::DurationSecs(s)) => {
                        self.laser.total_work_time_s = Some(*s);
                    }
                    (ReadOnlyRegister::TotalLaserWorkTime1, RegisterValue::DurationSecs(s)) => {
                        self.laser.tube1_firing_time_s = Some(*s);
                    }
                    (ReadOnlyRegister::TotalWorkNumber, RegisterValue::Count(c)) => {
                        if let Some(prev) = prev_work_count {
                            if *c > prev {
                                let msg = format!("Work count incremented: {prev} -> {c}");
                                self.push_event("ok", msg.clone());
                                emitted.push(self.make_loki_event(
                                    "info",
                                    "job_completed",
                                    msg,
                                    Some(serde_json::json!({
                                        "prev_work_count": prev,
                                        "work_count": c,
                                        "previous_job_time_ms": self.laser.previous_job_time_ms,
                                    })),
                                ));
                            }
                        }
                        self.laser.total_work_count = Some(*c);
                    }
                    (ReadOnlyRegister::PreviousWorkTime, RegisterValue::DurationMs(ms)) => {
                        self.laser.previous_job_time_ms = Some(*ms);
                    }
                    (ReadOnlyRegister::TotalDocNumber, RegisterValue::Count(c)) => {
                        self.laser.stored_files = Some(*c);
                    }
                    (ReadOnlyRegister::FlashTotalSpace, RegisterValue::Bytes(b)) => {
                        self.laser.flash_total_bytes = Some(*b);
                    }
                    (ReadOnlyRegister::FlashFreeSpace, RegisterValue::Bytes(b)) => {
                        self.laser.flash_free_bytes = Some(*b);
                    }
                    (ReadOnlyRegister::TotalTravelX, RegisterValue::Meters(m)) => {
                        self.laser.total_travel_x_m = Some(*m);
                    }
                    (ReadOnlyRegister::TotalTravelY, RegisterValue::Meters(m)) => {
                        self.laser.total_travel_y_m = Some(*m);
                    }
                    _ => {}
                }
            }

            let row = RegisterRow {
                id: format!("{:?}", o.register),
                label: o.register.label().to_string(),
                address_hex: format!("0x{:04X}", o.address),
                display_value: match (&o.value, &o.parse_error) {
                    (Some(v), _) => v.to_string(),
                    (None, Some(err)) => format!("parse error: {err}"),
                    (None, None) => "no reply".to_string(),
                },
                ack_hex: o.ack_wire_byte.map(|b| format!("0x{b:02X}")),
                ack_ok: o.ack_matched_expected,
                wire_hex: o.raw_reply_hex.clone(),
                plain_hex: o.unswizzled_reply_hex.clone(),
                rtt_ms: o.rtt_ms,
                updated_at: now,
            };

            if let Some(existing) = self.registers.iter_mut().find(|r| r.id == row.id) {
                *existing = row;
            } else {
                self.registers.push(row);
            }
        }

        if !outcomes.is_empty() {
            let avg_rtt_ms = rtt_sum / (outcomes.len() as f64);
            if self.rtt_history.len() >= MAX_RTT_SAMPLES {
                self.rtt_history.pop_front();
            }
            self.rtt_history.push_back(RttSample {
                ts: now,
                avg_rtt_ms,
                max_rtt_ms: rtt_max,
            });
        }

        if let (Some(x_mm), Some(y_mm)) = (self.laser.pos_x_mm, self.laser.pos_y_mm) {
            let moved = self
                .head_trail
                .back()
                .map(|last| (last.x_mm - x_mm).abs() > 0.05 || (last.y_mm - y_mm).abs() > 0.05)
                .unwrap_or(true);
            if moved {
                if self.head_trail.len() >= MAX_TRAIL_POINTS {
                    self.head_trail.pop_front();
                }
                self.head_trail.push_back(TrailPoint {
                    ts: now,
                    x_mm,
                    y_mm,
                });
            }
        }

        self.poll_count += 1;
        self.last_updated = Some(now);
        self.last_error = None;
        self.bridge_reachable = true;
        self.laser_up = true;
        self.connection_status = if self.polling_paused {
            ConnectionStatus::Paused
        } else {
            ConnectionStatus::Connected
        };
        (emitted, job_just_finished)
    }

    pub fn make_loki_event(
        &self,
        level: &str,
        event_type: &str,
        message: impl Into<String>,
        extra: Option<serde_json::Value>,
    ) -> LokiEvent {
        LokiEvent {
            ts: Utc::now(),
            level: level.to_string(),
            event_type: event_type.to_string(),
            controller: self
                .laser
                .mainboard_version
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            bridge_target: self.bridge_target.clone(),
            message: message.into(),
            extra,
        }
    }

    pub fn to_metric_sample(&self) -> LaserMetricSample {
        let latest_rtt = self.rtt_history.back();
        LaserMetricSample {
            bridge_target: self.bridge_target.clone(),
            bridge_version: self
                .bridge_version
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            ruida_magic_hex: self.ruida_magic_hex.clone(),
            bridge_reachable: self.bridge_reachable,
            laser_up: self.laser_up,
            client_active: self.lightburn_client_active,
            polling_paused: self.polling_paused,
            polls_total: self.poll_count,
            poll_errors_total: self.poll_errors,
            dpi_jobs_completed: self.dpi_jobs_completed,
            dpi_jobs_aborted: self.dpi_jobs_aborted,
            dpi_bytes_total: self.dpi_bytes_total,
            dpi_cut_distance_m_total: self.dpi_cut_distance_mm_total / 1000.0,
            avg_rtt_ms: latest_rtt.map(|r| r.avg_rtt_ms),
            max_rtt_ms: latest_rtt.map(|r| r.max_rtt_ms),
            controller: self
                .laser
                .mainboard_version
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            card_id_hex: self
                .laser
                .card_id_hex
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            machine_status: self.laser.machine_status.clone(),
            bed_x_mm: self.laser.bed_x_mm,
            bed_y_mm: self.laser.bed_y_mm,
            pos_x_mm: self.laser.pos_x_mm,
            pos_y_mm: self.laser.pos_y_mm,
            pos_z_mm: self.laser.pos_z_mm,
            total_open_time_s: self.laser.total_open_time_s,
            total_work_time_s: self.laser.total_work_time_s,
            tube1_firing_time_s: self.laser.tube1_firing_time_s,
            total_work_count: self.laser.total_work_count,
            previous_job_time_ms: self.laser.previous_job_time_ms,
            stored_files: self.laser.stored_files,
            flash_total_bytes: self.laser.flash_total_bytes,
            flash_free_bytes: self.laser.flash_free_bytes,
            total_travel_x_m: self.laser.total_travel_x_m,
            total_travel_y_m: self.laser.total_travel_y_m,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum WsMessage {
    Snapshot(TelemetrySnapshot),
}
