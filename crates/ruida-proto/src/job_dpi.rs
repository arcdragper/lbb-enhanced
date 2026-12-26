//! Passive streaming Ruida `.rd` job Deep Packet Inspection (DPI) parser.
//!
//! Feeds raw unswizzled command bytes extracted from LightBurn Bridge `'L'` frames
//! across arbitrary UDP packet boundaries and reconstructs:
//! - Job filename (`0xE7 0x01`) and bounding box (`0xE7 0x03` / `0xE7 0x07`)
//! - Layer metadata: speeds (`0xC9`), min/max power (`0xC6`), colors (`0xCA 0x05`/`0x06`), air assist (`0xCA 0x01`)
//! - Decimated 2D vector toolpaths (`0x88`/`0x89`/`0x8A`/`0x8B` moves & `0xA8`/`0xA9`/`0xAA`/`0xAB` cuts)
//! - Cut vs rapid travel distances, packet/byte counts, and job lifecycle (`Uploading` -> `Completed`)
//!
//! Exploits Ruida's MSB framing invariant: every command opcode has bit 7 set (`>= 0x80`)
//! and every parameter byte has bit 7 clear (`< 0x80`), so unknown opcodes never cause desync.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::encoding::{decode_i14, decode_i32, decode_u14, decode_u35};

/// Maximum vector segments retained per job preview so browser SVG rendering stays crisp and fast.
pub const MAX_PREVIEW_SEGMENTS: usize = 6_000;

/// A single 2D vector move or cut segment in millimeters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorSegment {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub cut: bool,
    pub layer: u8,
    pub color: String,
}

/// Decoded layer parameters from `0xC6`, `0xC9`, and `0xCA` opcodes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JobLayer {
    pub index: u8,
    pub color: String,
    pub speed_mm_s: Option<f64>,
    pub min_power_pct: Option<f64>,
    pub max_power_pct: Option<f64>,
    pub air_assist: Option<bool>,
}

/// Lifecycle state of an intercepted `.rd` job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Uploading,
    Completed,
    Aborted,
}

/// Complete passive DPI summary and renderable toolpath preview for a LightBurn `.rd` job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobPreview {
    pub id: u64,
    pub name: String,
    pub status: JobStatus,
    pub bytes_transferred: u64,
    pub packet_count: u64,
    pub command_count: u64,
    pub cut_segment_count: u64,
    pub travel_segment_count: u64,
    pub cut_distance_mm: f64,
    pub travel_distance_mm: f64,
    pub bbox_min_mm: Option<[f64; 2]>,
    pub bbox_max_mm: Option<[f64; 2]>,
    pub layers: Vec<JobLayer>,
    pub segments: Vec<VectorSegment>,
    pub segments_truncated: bool,
}

/// Lifecycle notifications emitted by [`JobStreamParser`].
#[derive(Debug, Clone)]
pub enum JobDpiEvent {
    /// A new `.rd` job upload/stream began.
    Started(JobPreview),
    /// Periodic/incremental progress update while streaming.
    Updated(JobPreview),
    /// Job finished cleanly (`0xD7` EOF) or session closed with geometry.
    Finished(JobPreview),
}

/// Stateful streaming parser for unswizzled Ruida command bytes.
pub struct JobStreamParser {
    next_job_id: u64,
    pending_cmd: Vec<u8>,
    active: Option<ActiveBuilder>,
}

struct ActiveBuilder {
    id: u64,
    name: String,
    bytes_transferred: u64,
    packet_count: u64,
    command_count: u64,
    cut_segment_count: u64,
    travel_segment_count: u64,
    cut_distance_mm: f64,
    travel_distance_mm: f64,
    bbox_min_mm: Option<[f64; 2]>,
    bbox_max_mm: Option<[f64; 2]>,
    geom_min_mm: Option<[f64; 2]>,
    geom_max_mm: Option<[f64; 2]>,
    cur_x_um: i64,
    cur_y_um: i64,
    has_pos: bool,
    cur_layer: u8,
    cur_color: String,
    layers: BTreeMap<u8, JobLayer>,
    segments: Vec<VectorSegment>,
    segments_truncated: bool,
    announced_start: bool,
}

impl ActiveBuilder {
    fn new(id: u64) -> Self {
        Self {
            id,
            name: format!("job-{id}"),
            bytes_transferred: 0,
            packet_count: 0,
            command_count: 0,
            cut_segment_count: 0,
            travel_segment_count: 0,
            cut_distance_mm: 0.0,
            travel_distance_mm: 0.0,
            bbox_min_mm: None,
            bbox_max_mm: None,
            geom_min_mm: None,
            geom_max_mm: None,
            cur_x_um: 0,
            cur_y_um: 0,
            has_pos: false,
            cur_layer: 0,
            cur_color: "#f59e0b".to_string(),
            layers: BTreeMap::new(),
            segments: Vec::new(),
            segments_truncated: false,
            announced_start: false,
        }
    }

    fn ensure_layer(&mut self, idx: u8) -> &mut JobLayer {
        self.layers.entry(idx).or_insert_with(|| JobLayer {
            index: idx,
            color: default_layer_color(idx).to_string(),
            ..Default::default()
        })
    }

    fn record_move(&mut self, nx_um: i64, ny_um: i64, cut: bool) {
        let x1 = (self.cur_x_um as f64) / 1000.0;
        let y1 = (self.cur_y_um as f64) / 1000.0;
        let x2 = (nx_um as f64) / 1000.0;
        let y2 = (ny_um as f64) / 1000.0;

        if self.has_pos {
            let dist = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
            if cut {
                self.cut_segment_count += 1;
                self.cut_distance_mm += dist;
                self.expand_geom(x1, y1);
                self.expand_geom(x2, y2);
            } else {
                self.travel_segment_count += 1;
                self.travel_distance_mm += dist;
            }

            if self.segments.len() < MAX_PREVIEW_SEGMENTS {
                let color = self
                    .layers
                    .get(&self.cur_layer)
                    .map(|l| l.color.clone())
                    .unwrap_or_else(|| self.cur_color.clone());
                self.segments.push(VectorSegment {
                    x1: x1 as f32,
                    y1: y1 as f32,
                    x2: x2 as f32,
                    y2: y2 as f32,
                    cut,
                    layer: self.cur_layer,
                    color,
                });
            } else {
                self.segments_truncated = true;
            }
        } else if cut {
            self.expand_geom(x2, y2);
        }

        self.cur_x_um = nx_um;
        self.cur_y_um = ny_um;
        self.has_pos = true;
    }

    fn expand_geom(&mut self, x: f64, y: f64) {
        match &mut self.geom_min_mm {
            Some(m) => {
                m[0] = m[0].min(x);
                m[1] = m[1].min(y);
            }
            None => self.geom_min_mm = Some([x, y]),
        }
        match &mut self.geom_max_mm {
            Some(m) => {
                m[0] = m[0].max(x);
                m[1] = m[1].max(y);
            }
            None => self.geom_max_mm = Some([x, y]),
        }
    }

    fn has_meaningful_job(&self) -> bool {
        self.cut_segment_count > 0 || self.bbox_min_mm.is_some() || !self.layers.is_empty()
    }

    fn snapshot(&self, status: JobStatus) -> JobPreview {
        JobPreview {
            id: self.id,
            name: self.name.clone(),
            status,
            bytes_transferred: self.bytes_transferred,
            packet_count: self.packet_count,
            command_count: self.command_count,
            cut_segment_count: self.cut_segment_count,
            travel_segment_count: self.travel_segment_count,
            cut_distance_mm: self.cut_distance_mm,
            travel_distance_mm: self.travel_distance_mm,
            bbox_min_mm: self.bbox_min_mm.or(self.geom_min_mm),
            bbox_max_mm: self.bbox_max_mm.or(self.geom_max_mm),
            layers: self.layers.values().cloned().collect(),
            segments: self.segments.clone(),
            segments_truncated: self.segments_truncated,
        }
    }
}

impl Default for JobStreamParser {
    fn default() -> Self {
        Self::new()
    }
}

impl JobStreamParser {
    pub fn new() -> Self {
        Self {
            next_job_id: 1,
            pending_cmd: Vec::with_capacity(64),
            active: None,
        }
    }

    /// Feed one unswizzled outbound Ruida UDP datagram payload into the passive parser.
    ///
    /// Returns any lifecycle events triggered by this packet.
    pub fn feed_unswizzled(&mut self, data: &[u8]) -> Vec<JobDpiEvent> {
        let mut events = Vec::new();
        if data.is_empty() {
            return events;
        }

        // Ignore pure single memory-read queries (0xDA 0x00) when no job is active.
        if self.active.is_none() && data.len() == 4 && data[0] == 0xDA && data[1] == 0x00 {
            return events;
        }

        if let Some(active) = &mut self.active {
            active.bytes_transferred += data.len() as u64;
            active.packet_count += 1;
        }

        for &b in data {
            if b >= 0x80 {
                if !self.pending_cmd.is_empty() {
                    let cmd = std::mem::take(&mut self.pending_cmd);
                    self.process_command(&cmd, data.len() as u64, &mut events);
                }
                self.pending_cmd.push(b);
            } else if !self.pending_cmd.is_empty() {
                self.pending_cmd.push(b);
            }
        }

        // Flush single-byte terminators immediately (e.g. 0xD7 EOF at end of packet).
        if self.pending_cmd.as_slice() == [0xD7] {
            let cmd = std::mem::take(&mut self.pending_cmd);
            self.process_command(&cmd, 0, &mut events);
        }

        if let Some(active) = &mut self.active {
            if active.has_meaningful_job() {
                if !active.announced_start {
                    active.announced_start = true;
                    events.push(JobDpiEvent::Started(active.snapshot(JobStatus::Uploading)));
                } else if active.packet_count % 8 == 0 {
                    events.push(JobDpiEvent::Updated(active.snapshot(JobStatus::Uploading)));
                }
            }
        }

        events
    }

    /// Called when the LightBurn TCP session closes; flushes any pending command and
    /// finalizes an active job if one was in progress.
    pub fn finish_session(&mut self, aborted: bool) -> Vec<JobDpiEvent> {
        let mut events = Vec::new();
        if !self.pending_cmd.is_empty() {
            let cmd = std::mem::take(&mut self.pending_cmd);
            self.process_command(&cmd, 0, &mut events);
        }
        if let Some(active) = self.active.take() {
            if active.has_meaningful_job() {
                let status = if aborted {
                    JobStatus::Aborted
                } else {
                    JobStatus::Completed
                };
                events.push(JobDpiEvent::Finished(active.snapshot(status)));
            }
        }
        events
    }

    fn ensure_active(&mut self, initial_bytes: u64) -> &mut ActiveBuilder {
        if self.active.is_none() {
            let id = self.next_job_id;
            self.next_job_id += 1;
            let mut b = ActiveBuilder::new(id);
            b.bytes_transferred = initial_bytes;
            b.packet_count = 1;
            self.active = Some(b);
        }
        self.active.as_mut().unwrap()
    }

    fn process_command(
        &mut self,
        cmd: &[u8],
        packet_bytes: u64,
        events: &mut Vec<JobDpiEvent>,
    ) {
        if cmd.is_empty() {
            return;
        }
        let op = cmd[0];

        // Ignore read-only / non-job control opcodes.
        if matches!(op, 0xCC | 0xCD | 0xCE | 0xCF | 0xDA) {
            return;
        }

        match op {
            // End Of File — finalize active job cleanly!
            0xD7 => {
                if let Some(mut active) = self.active.take() {
                    active.command_count += 1;
                    if active.has_meaningful_job() {
                        events.push(JobDpiEvent::Finished(active.snapshot(JobStatus::Completed)));
                    }
                }
            }

            // Absolute Move (0x88) / Cut (0xA8): [op, x(5), y(5)]
            0x88 | 0xA8 if cmd.len() >= 11 => {
                let x = i64::from(decode_i32([cmd[1], cmd[2], cmd[3], cmd[4], cmd[5]]));
                let y = i64::from(decode_i32([cmd[6], cmd[7], cmd[8], cmd[9], cmd[10]]));
                let b = self.ensure_active(packet_bytes);
                b.command_count += 1;
                b.record_move(x, y, op == 0xA8);
            }

            // Relative Move (0x89) / Cut (0xA9): [op, dx(2), dy(2)]
            0x89 | 0xA9 if cmd.len() >= 5 => {
                let dx = i64::from(decode_i14([cmd[1], cmd[2]]));
                let dy = i64::from(decode_i14([cmd[3], cmd[4]]));
                let b = self.ensure_active(packet_bytes);
                b.command_count += 1;
                let nx = b.cur_x_um + dx;
                let ny = b.cur_y_um + dy;
                b.record_move(nx, ny, op == 0xA9);
            }

            // Horizontal Relative Move (0x8A) / Cut (0xAA): [op, dx(2)]
            0x8A | 0xAA if cmd.len() >= 3 => {
                let dx = i64::from(decode_i14([cmd[1], cmd[2]]));
                let b = self.ensure_active(packet_bytes);
                b.command_count += 1;
                let nx = b.cur_x_um + dx;
                let ny = b.cur_y_um;
                b.record_move(nx, ny, op == 0xAA);
            }

            // Vertical Relative Move (0x8B) / Cut (0xAB): [op, dy(2)]
            0x8B | 0xAB if cmd.len() >= 3 => {
                let dy = i64::from(decode_i14([cmd[1], cmd[2]]));
                let b = self.ensure_active(packet_bytes);
                b.command_count += 1;
                let nx = b.cur_x_um;
                let ny = b.cur_y_um + dy;
                b.record_move(nx, ny, op == 0xAB);
            }

            // Laser power commands (0xC6)
            0xC6 if cmd.len() >= 4 => {
                let sub = cmd[1];
                match sub {
                    0x01 => {
                        let pct = f64::from(decode_u14([cmd[2], cmd[3]])) / 163.84;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        let layer = b.cur_layer;
                        b.ensure_layer(layer).min_power_pct = Some(round1(pct));
                    }
                    0x02 => {
                        let pct = f64::from(decode_u14([cmd[2], cmd[3]])) / 163.84;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        let layer = b.cur_layer;
                        b.ensure_layer(layer).max_power_pct = Some(round1(pct));
                    }
                    0x31 if cmd.len() >= 5 => {
                        let part = cmd[2];
                        let pct = f64::from(decode_u14([cmd[3], cmd[4]])) / 163.84;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.ensure_layer(part).min_power_pct = Some(round1(pct));
                    }
                    0x32 if cmd.len() >= 5 => {
                        let part = cmd[2];
                        let pct = f64::from(decode_u14([cmd[3], cmd[4]])) / 163.84;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.ensure_layer(part).max_power_pct = Some(round1(pct));
                    }
                    _ => {}
                }
            }

            // Speed commands (0xC9)
            0xC9 if cmd.len() >= 7 => {
                let sub = cmd[1];
                if sub == 0x02 {
                    let mm_s = (decode_u35([cmd[2], cmd[3], cmd[4], cmd[5], cmd[6]]) as f64) / 1000.0;
                    let b = self.ensure_active(packet_bytes);
                    b.command_count += 1;
                    let layer = b.cur_layer;
                    b.ensure_layer(layer).speed_mm_s = Some(round1(mm_s));
                } else if sub == 0x04 && cmd.len() >= 8 {
                    let part = cmd[2];
                    let mm_s = (decode_u35([cmd[3], cmd[4], cmd[5], cmd[6], cmd[7]]) as f64) / 1000.0;
                    let b = self.ensure_active(packet_bytes);
                    b.command_count += 1;
                    b.ensure_layer(part).speed_mm_s = Some(round1(mm_s));
                }
            }

            // Layer metadata & color (0xCA)
            0xCA if cmd.len() >= 3 => {
                let sub = cmd[1];
                match sub {
                    0x01 if cmd[2] == 0x12 || cmd[2] == 0x13 => {
                        let air = cmd[2] == 0x13;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        let layer = b.cur_layer;
                        b.ensure_layer(layer).air_assist = Some(air);
                    }
                    0x02 => {
                        let part = cmd[2];
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.cur_layer = part;
                        b.ensure_layer(part);
                    }
                    0x05 if cmd.len() >= 7 => {
                        let c = decode_u35([cmd[2], cmd[3], cmd[4], cmd[5], cmd[6]]);
                        let hex = format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.cur_color = hex.clone();
                        let layer = b.cur_layer;
                        b.ensure_layer(layer).color = hex;
                    }
                    0x06 if cmd.len() >= 8 => {
                        let part = cmd[2];
                        let c = decode_u35([cmd[3], cmd[4], cmd[5], cmd[6], cmd[7]]);
                        let hex = format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.ensure_layer(part).color = hex;
                    }
                    _ => {}
                }
            }

            // Job header / filename / bounding box (0xE7)
            0xE7 if cmd.len() >= 2 => {
                let sub = cmd[1];
                match sub {
                    // 0xE7 0x01 <filename\0>
                    0x01 if cmd.len() > 2 => {
                        let raw_name = cmd[2..].split(|&c| c == 0).next().unwrap_or(&cmd[2..]);
                        let cleaned = String::from_utf8_lossy(raw_name).trim().to_string();
                        if !cleaned.is_empty() {
                            let b = self.ensure_active(packet_bytes);
                            b.command_count += 1;
                            b.name = cleaned;
                        }
                    }
                    // 0xE7 0x03 <x_min(5)> <y_min(5)> Process TopLeft
                    0x03 if cmd.len() >= 12 => {
                        let x = f64::from(decode_i32([cmd[2], cmd[3], cmd[4], cmd[5], cmd[6]])) / 1000.0;
                        let y = f64::from(decode_i32([cmd[7], cmd[8], cmd[9], cmd[10], cmd[11]])) / 1000.0;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.bbox_min_mm = Some([x, y]);
                    }
                    // 0xE7 0x07 <x_max(5)> <y_max(5)> Process BottomRight
                    0x07 if cmd.len() >= 12 => {
                        let x = f64::from(decode_i32([cmd[2], cmd[3], cmd[4], cmd[5], cmd[6]])) / 1000.0;
                        let y = f64::from(decode_i32([cmd[7], cmd[8], cmd[9], cmd[10], cmd[11]])) / 1000.0;
                        let b = self.ensure_active(packet_bytes);
                        b.command_count += 1;
                        b.bbox_max_mm = Some([x, y]);
                    }
                    _ => {}
                }
            }

            _ => {
                if let Some(active) = &mut self.active {
                    active.command_count += 1;
                }
            }
        }
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn default_layer_color(layer: u8) -> &'static str {
    const PALETTE: &[&str] = &[
        "#f59e0b", "#38bdf8", "#fb7185", "#34d399", "#a78bfa", "#f97316", "#22d3ee", "#e879f9",
    ];
    PALETTE[(layer as usize) % PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{encode_u14, encode_u35};

    #[test]
    fn parses_synthetic_lightburn_square_job_across_chunks() {
        let mut stream = Vec::new();
        // Filename: "coaster.rd\0"
        stream.extend_from_slice(&[0xE7, 0x01]);
        stream.extend_from_slice(b"coaster\0");
        // Bounding box: (100mm, 50mm) -> (200mm, 150mm)
        stream.extend_from_slice(&[0xE7, 0x03]);
        stream.extend_from_slice(&encode_u35(100_000));
        stream.extend_from_slice(&encode_u35(50_000));
        stream.extend_from_slice(&[0xE7, 0x07]);
        stream.extend_from_slice(&encode_u35(200_000));
        stream.extend_from_slice(&encode_u35(150_000));
        // Layer 0 speed 25 mm/s, power 15%..65%, air assist ON
        stream.extend_from_slice(&[0xCA, 0x02, 0x00]);
        stream.extend_from_slice(&[0xCA, 0x01, 0x13]);
        stream.extend_from_slice(&[0xC9, 0x04, 0x00]);
        stream.extend_from_slice(&encode_u35(25_000));
        stream.extend_from_slice(&[0xC6, 0x31, 0x00]);
        stream.extend_from_slice(&encode_u14((15.0 * 163.84) as u16));
        stream.extend_from_slice(&[0xC6, 0x32, 0x00]);
        stream.extend_from_slice(&encode_u14((65.0 * 163.84) as u16));
        // Move to (100, 50), cut 100x100mm square
        stream.push(0x88);
        stream.extend_from_slice(&encode_u35(100_000));
        stream.extend_from_slice(&encode_u35(50_000));
        for (x, y) in [(200_000, 50_000), (200_000, 150_000), (100_000, 150_000), (100_000, 50_000)]
        {
            stream.push(0xA8);
            stream.extend_from_slice(&encode_u35(x));
            stream.extend_from_slice(&encode_u35(y));
        }
        // EOF
        stream.push(0xD7);

        let mut parser = JobStreamParser::new();
        let mut finished = None;
        // Feed in small arbitrary chunks (13 bytes) to prove cross-packet framing works!
        for chunk in stream.chunks(13) {
            for ev in parser.feed_unswizzled(chunk) {
                if let JobDpiEvent::Finished(job) = ev {
                    finished = Some(job);
                }
            }
        }

        let job = finished.expect("should emit Finished on 0xD7");
        assert_eq!(job.name, "coaster");
        assert_eq!(job.status, JobStatus::Completed);
        assert_eq!(job.cut_segment_count, 4);
        assert!((job.cut_distance_mm - 400.0).abs() < 0.1);
        assert_eq!(job.bbox_min_mm, Some([100.0, 50.0]));
        assert_eq!(job.bbox_max_mm, Some([200.0, 150.0]));
        assert_eq!(job.layers.len(), 1);
        assert_eq!(job.layers[0].speed_mm_s, Some(25.0));
        assert_eq!(job.layers[0].air_assist, Some(true));
        assert!((job.layers[0].max_power_pct.unwrap() - 65.0).abs() < 0.2);
    }

    #[test]
    fn ignores_pure_read_only_register_queries() {
        let mut parser = JobStreamParser::new();
        assert!(parser.feed_unswizzled(&[0xDA, 0x00, 0x05, 0x7F]).is_empty());
        assert!(parser.finish_session(false).is_empty());
    }
}
