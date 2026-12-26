//! Prometheus / VictoriaMetrics text exposition renderer (`0.0.4`).

use std::fmt::Write;

use ruida_proto::MachineStatusBits;

pub const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Normalized snapshot of bridge and laser telemetry for Prometheus exposition.
#[derive(Debug, Clone)]
pub struct LaserMetricSample {
    pub bridge_target: String,
    pub bridge_version: String,
    pub ruida_magic_hex: String,
    pub bridge_reachable: bool,
    pub laser_up: bool,
    pub client_active: bool,
    pub polling_paused: bool,
    pub polls_total: u64,
    pub poll_errors_total: u64,
    pub dpi_jobs_completed: u64,
    pub dpi_jobs_aborted: u64,
    pub dpi_bytes_total: u64,
    pub dpi_cut_distance_m_total: f64,
    pub avg_rtt_ms: Option<f64>,
    pub max_rtt_ms: Option<f64>,
    pub controller: String,
    pub card_id_hex: String,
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

fn escape_label(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Render all available metrics in standard Prometheus / VictoriaMetrics text format.
pub fn render_prometheus_metrics(s: &LaserMetricSample) -> String {
    let mut out = String::with_capacity(4096);
    let target = escape_label(&s.bridge_target);
    let bver = escape_label(&s.bridge_version);
    let ctrl = escape_label(&s.controller);
    let card = escape_label(&s.card_id_hex);
    let magic = escape_label(&s.ruida_magic_hex);

    let _ = writeln!(out, "# HELP lbb_bridge_reachable Whether the LightBurn Bridge TCP :5005 'P' probe succeeded (1=reachable, 0=unreachable).");
    let _ = writeln!(out, "# TYPE lbb_bridge_reachable gauge");
    let _ = writeln!(
        out,
        "lbb_bridge_reachable{{target=\"{target}\",version=\"{bver}\"}} {}",
        if s.bridge_reachable { 1 } else { 0 }
    );

    let _ = writeln!(out, "# HELP lbb_laser_up Whether the Ruida laser controller responded to the last read-only telemetry poll (1=powered on, 0=off/unreachable).");
    let _ = writeln!(out, "# TYPE lbb_laser_up gauge");
    let _ = writeln!(
        out,
        "lbb_laser_up{{target=\"{target}\",controller=\"{ctrl}\"}} {}",
        if s.laser_up { 1 } else { 0 }
    );

    let _ = writeln!(out, "# HELP lbb_bridge_up Whether both the bridge and Ruida controller responded on the last poll (1=up, 0=down).");
    let _ = writeln!(out, "# TYPE lbb_bridge_up gauge");
    let _ = writeln!(
        out,
        "lbb_bridge_up{{target=\"{target}\",version=\"{bver}\"}} {}",
        if s.bridge_reachable && s.laser_up { 1 } else { 0 }
    );

    let _ = writeln!(out, "# HELP lbb_bridge_client_active Whether a LightBurn Desktop client is currently connected to the TCP :5005 proxy/bridge (1=active, 0=idle).");
    let _ = writeln!(out, "# TYPE lbb_bridge_client_active gauge");
    let _ = writeln!(
        out,
        "lbb_bridge_client_active{{target=\"{target}\"}} {}",
        if s.client_active { 1 } else { 0 }
    );

    let _ = writeln!(out, "# HELP lbb_dpi_jobs_total Total LightBurn .rd jobs observed by passive Deep Packet Inspection.");
    let _ = writeln!(out, "# TYPE lbb_dpi_jobs_total counter");
    let _ = writeln!(
        out,
        "lbb_dpi_jobs_total{{controller=\"{ctrl}\",status=\"completed\"}} {}",
        s.dpi_jobs_completed
    );
    let _ = writeln!(
        out,
        "lbb_dpi_jobs_total{{controller=\"{ctrl}\",status=\"aborted\"}} {}",
        s.dpi_jobs_aborted
    );

    let _ = writeln!(out, "# HELP lbb_dpi_job_bytes_total Total unswizzled .rd job bytes observed by passive DPI.");
    let _ = writeln!(out, "# TYPE lbb_dpi_job_bytes_total counter");
    let _ = writeln!(
        out,
        "lbb_dpi_job_bytes_total{{controller=\"{ctrl}\"}} {}",
        s.dpi_bytes_total
    );

    let _ = writeln!(out, "# HELP lbb_dpi_cut_distance_meters_total Cumulative vector cut distance observed by passive DPI in meters.");
    let _ = writeln!(out, "# TYPE lbb_dpi_cut_distance_meters_total counter");
    let _ = writeln!(
        out,
        "lbb_dpi_cut_distance_meters_total{{controller=\"{ctrl}\"}} {:.3}",
        s.dpi_cut_distance_m_total
    );

    let _ = writeln!(out, "# HELP lbb_bridge_polling_paused Whether read-only polling is currently paused (1=paused, 0=active).");
    let _ = writeln!(out, "# TYPE lbb_bridge_polling_paused gauge");
    let _ = writeln!(
        out,
        "lbb_bridge_polling_paused{{target=\"{target}\"}} {}",
        if s.polling_paused { 1 } else { 0 }
    );

    let _ = writeln!(out, "# HELP lbb_bridge_polls_total Total successful read-only telemetry polls.");
    let _ = writeln!(out, "# TYPE lbb_bridge_polls_total counter");
    let _ = writeln!(out, "lbb_bridge_polls_total{{target=\"{target}\"}} {}", s.polls_total);

    let _ = writeln!(out, "# HELP lbb_bridge_poll_errors_total Total failed read-only telemetry polls.");
    let _ = writeln!(out, "# TYPE lbb_bridge_poll_errors_total counter");
    let _ = writeln!(
        out,
        "lbb_bridge_poll_errors_total{{target=\"{target}\"}} {}",
        s.poll_errors_total
    );

    if let (Some(avg_ms), Some(max_ms)) = (s.avg_rtt_ms, s.max_rtt_ms) {
        let _ = writeln!(out, "# HELP lbb_bridge_query_rtt_seconds Round-trip latency for Ruida register queries via the bridge.");
        let _ = writeln!(out, "# TYPE lbb_bridge_query_rtt_seconds gauge");
        let _ = writeln!(
            out,
            "lbb_bridge_query_rtt_seconds{{target=\"{target}\",stat=\"avg\"}} {:.6}",
            avg_ms / 1000.0
        );
        let _ = writeln!(
            out,
            "lbb_bridge_query_rtt_seconds{{target=\"{target}\",stat=\"max\"}} {:.6}",
            max_ms / 1000.0
        );
    }

    let _ = writeln!(out, "# HELP lbb_laser_info Static controller identity metadata (always 1).");
    let _ = writeln!(out, "# TYPE lbb_laser_info gauge");
    let _ = writeln!(
        out,
        "lbb_laser_info{{controller=\"{ctrl}\",card_id=\"{card}\",magic=\"{magic}\",target=\"{target}\"}} 1"
    );

    if let Some(ms) = &s.machine_status {
        let _ = writeln!(out, "# HELP lbb_laser_status_raw Raw Ruida 0x0200 machine status bitmask.");
        let _ = writeln!(out, "# TYPE lbb_laser_status_raw gauge");
        let _ = writeln!(out, "lbb_laser_status_raw{{controller=\"{ctrl}\"}} {}", ms.raw);

        let _ = writeln!(out, "# HELP lbb_laser_running Whether the laser controller reports an active job (1=running, 0=idle).");
        let _ = writeln!(out, "# TYPE lbb_laser_running gauge");
        let _ = writeln!(
            out,
            "lbb_laser_running{{controller=\"{ctrl}\"}} {}",
            if ms.job_running { 1 } else { 0 }
        );

        let _ = writeln!(out, "# HELP lbb_laser_paused Whether the laser controller is paused/held (1=paused, 0=not paused).");
        let _ = writeln!(out, "# TYPE lbb_laser_paused gauge");
        let _ = writeln!(
            out,
            "lbb_laser_paused{{controller=\"{ctrl}\"}} {}",
            if ms.is_paused { 1 } else { 0 }
        );

        let _ = writeln!(out, "# HELP lbb_laser_moving Whether the laser axes are currently moving (1=moving, 0=stopped).");
        let _ = writeln!(out, "# TYPE lbb_laser_moving gauge");
        let _ = writeln!(
            out,
            "lbb_laser_moving{{controller=\"{ctrl}\"}} {}",
            if ms.is_moving { 1 } else { 0 }
        );
    }

    if s.bed_x_mm.is_some() || s.bed_y_mm.is_some() {
        let _ = writeln!(out, "# HELP lbb_laser_bed_range_millimeters Configured controller bed envelope per axis in millimeters.");
        let _ = writeln!(out, "# TYPE lbb_laser_bed_range_millimeters gauge");
        if let Some(x) = s.bed_x_mm {
            let _ = writeln!(out, "lbb_laser_bed_range_millimeters{{controller=\"{ctrl}\",axis=\"x\"}} {x:.3}");
        }
        if let Some(y) = s.bed_y_mm {
            let _ = writeln!(out, "lbb_laser_bed_range_millimeters{{controller=\"{ctrl}\",axis=\"y\"}} {y:.3}");
        }
    }

    if s.pos_x_mm.is_some() || s.pos_y_mm.is_some() || s.pos_z_mm.is_some() {
        let _ = writeln!(out, "# HELP lbb_laser_head_position_millimeters Current laser head coordinate per axis in millimeters.");
        let _ = writeln!(out, "# TYPE lbb_laser_head_position_millimeters gauge");
        if let Some(x) = s.pos_x_mm {
            let _ = writeln!(out, "lbb_laser_head_position_millimeters{{controller=\"{ctrl}\",axis=\"x\"}} {x:.3}");
        }
        if let Some(y) = s.pos_y_mm {
            let _ = writeln!(out, "lbb_laser_head_position_millimeters{{controller=\"{ctrl}\",axis=\"y\"}} {y:.3}");
        }
        if let Some(z) = s.pos_z_mm {
            let _ = writeln!(out, "lbb_laser_head_position_millimeters{{controller=\"{ctrl}\",axis=\"z\"}} {z:.3}");
        }
    }

    if let Some(v) = s.total_open_time_s {
        let _ = writeln!(out, "# HELP lbb_laser_power_on_seconds_total Cumulative controller power-on time in seconds (register 0x0201).");
        let _ = writeln!(out, "# TYPE lbb_laser_power_on_seconds_total counter");
        let _ = writeln!(out, "lbb_laser_power_on_seconds_total{{controller=\"{ctrl}\"}} {v}");
    }

    if let Some(v) = s.total_work_time_s {
        let _ = writeln!(out, "# HELP lbb_laser_work_seconds_total Cumulative job execution time in seconds (register 0x0202).");
        let _ = writeln!(out, "# TYPE lbb_laser_work_seconds_total counter");
        let _ = writeln!(out, "lbb_laser_work_seconds_total{{controller=\"{ctrl}\"}} {v}");
    }

    if let Some(v) = s.tube1_firing_time_s {
        let _ = writeln!(out, "# HELP lbb_laser_tube_firing_seconds_total Cumulative laser tube firing time in seconds (register 0x0211).");
        let _ = writeln!(out, "# TYPE lbb_laser_tube_firing_seconds_total counter");
        let _ = writeln!(out, "lbb_laser_tube_firing_seconds_total{{controller=\"{ctrl}\",tube=\"1\"}} {v}");
    }

    if let Some(v) = s.total_work_count {
        let _ = writeln!(out, "# HELP lbb_laser_work_count_total Cumulative lifetime job count on the controller (register 0x0203).");
        let _ = writeln!(out, "# TYPE lbb_laser_work_count_total counter");
        let _ = writeln!(out, "lbb_laser_work_count_total{{controller=\"{ctrl}\"}} {v}");
    }

    if let Some(ms) = s.previous_job_time_ms {
        let _ = writeln!(out, "# HELP lbb_laser_previous_job_duration_seconds Duration of the most recent completed job in seconds (register 0x0208).");
        let _ = writeln!(out, "# TYPE lbb_laser_previous_job_duration_seconds gauge");
        let _ = writeln!(
            out,
            "lbb_laser_previous_job_duration_seconds{{controller=\"{ctrl}\"}} {:.3}",
            (ms as f64) / 1000.0
        );
    }

    if let Some(v) = s.stored_files {
        let _ = writeln!(out, "# HELP lbb_laser_stored_files Number of job files stored in controller flash (register 0x0205).");
        let _ = writeln!(out, "# TYPE lbb_laser_stored_files gauge");
        let _ = writeln!(out, "lbb_laser_stored_files{{controller=\"{ctrl}\"}} {v}");
    }

    if let Some(v) = s.flash_total_bytes {
        let _ = writeln!(out, "# HELP lbb_laser_flash_total_bytes Total controller onboard flash capacity in bytes (register 0x0206).");
        let _ = writeln!(out, "# TYPE lbb_laser_flash_total_bytes gauge");
        let _ = writeln!(out, "lbb_laser_flash_total_bytes{{controller=\"{ctrl}\"}} {v}");
    }

    if let Some(v) = s.flash_free_bytes {
        let _ = writeln!(out, "# HELP lbb_laser_flash_free_bytes Free controller onboard flash space in bytes (register 0x0207).");
        let _ = writeln!(out, "# TYPE lbb_laser_flash_free_bytes gauge");
        let _ = writeln!(out, "lbb_laser_flash_free_bytes{{controller=\"{ctrl}\"}} {v}");
    }

    if s.total_travel_x_m.is_some() || s.total_travel_y_m.is_some() {
        let _ = writeln!(out, "# HELP lbb_laser_axis_travel_meters_total Cumulative mechanical axis odometer in meters (registers 0x0223/0x0233).");
        let _ = writeln!(out, "# TYPE lbb_laser_axis_travel_meters_total counter");
        if let Some(x) = s.total_travel_x_m {
            let _ = writeln!(out, "lbb_laser_axis_travel_meters_total{{controller=\"{ctrl}\",axis=\"x\"}} {x}");
        }
        if let Some(y) = s.total_travel_y_m {
            let _ = writeln!(out, "lbb_laser_axis_travel_meters_total{{controller=\"{ctrl}\",axis=\"y\"}} {y}");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_prometheus_exposition() {
        let sample = LaserMetricSample {
            bridge_target: "192.168.5.153:5005".to_string(),
            bridge_version: "1.0".to_string(),
            ruida_magic_hex: "0x88".to_string(),
            bridge_reachable: true,
            laser_up: true,
            client_active: false,
            polling_paused: false,
            polls_total: 42,
            poll_errors_total: 1,
            dpi_jobs_completed: 3,
            dpi_jobs_aborted: 0,
            dpi_bytes_total: 128_000,
            dpi_cut_distance_m_total: 14.5,
            avg_rtt_ms: Some(5.2),
            max_rtt_ms: Some(9.8),
            controller: "RDLC-V8.01.68".to_string(),
            card_id_hex: "0x65106510".to_string(),
            machine_status: Some(MachineStatusBits::from_raw(0)),
            bed_x_mm: Some(900.0),
            bed_y_mm: Some(600.0),
            pos_x_mm: Some(880.122),
            pos_y_mm: Some(0.038),
            pos_z_mm: Some(3000.0),
            total_open_time_s: Some(12_381_240),
            total_work_time_s: Some(4_019_386),
            tube1_firing_time_s: Some(3_313_434),
            total_work_count: Some(14_465),
            previous_job_time_ms: Some(924_103),
            stored_files: Some(2),
            flash_total_bytes: Some(138_412_032),
            flash_free_bytes: Some(99_213_312),
            total_travel_x_m: Some(186_731),
            total_travel_y_m: Some(72_486),
        };

        let text = render_prometheus_metrics(&sample);
        assert!(text.contains("lbb_bridge_reachable{target=\"192.168.5.153:5005\",version=\"1.0\"} 1"));
        assert!(text.contains("lbb_laser_up{target=\"192.168.5.153:5005\",controller=\"RDLC-V8.01.68\"} 1"));
        assert!(text.contains("lbb_bridge_up{target=\"192.168.5.153:5005\",version=\"1.0\"} 1"));
        assert!(text.contains("lbb_laser_tube_firing_seconds_total{controller=\"RDLC-V8.01.68\",tube=\"1\"} 3313434"));
        assert!(text.contains("lbb_laser_previous_job_duration_seconds{controller=\"RDLC-V8.01.68\"} 924.103"));
        assert!(text.contains("lbb_laser_axis_travel_meters_total{controller=\"RDLC-V8.01.68\",axis=\"x\"} 186731"));
        assert!(text.contains("lbb_dpi_jobs_total{controller=\"RDLC-V8.01.68\",status=\"completed\"} 3"));
    }
}
