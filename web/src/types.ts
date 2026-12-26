export type ConnectionStatus = 'connecting' | 'connected' | 'paused' | 'error';

export interface MachineStatusBits {
  raw: number;
  state_hint: string;
  is_moving: boolean;
  is_paused: boolean;
  job_running: boolean;
}

export interface BridgeProbeReport {
  target: string;
  version: { major: number; minor: number };
  rtt_ms: number;
}

export interface RttSample {
  ts: string;
  avg_rtt_ms: number;
  max_rtt_ms: number;
}

export interface TrailPoint {
  ts: string;
  x_mm: number;
  y_mm: number;
}

export interface ActivityEvent {
  ts: string;
  level: string;
  message: string;
}

export interface RegisterRow {
  id: string;
  label: string;
  address_hex: string;
  display_value: string;
  ack_hex: string | null;
  ack_ok: boolean;
  wire_hex: string;
  plain_hex: string;
  rtt_ms: number;
  updated_at: string;
}

export interface VectorSegment {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  cut: boolean;
  layer: number;
  color: string;
}

export interface JobLayer {
  index: number;
  color: string;
  speed_mm_s: number | null;
  min_power_pct: number | null;
  max_power_pct: number | null;
  air_assist: boolean | null;
}

export type JobStatus = 'uploading' | 'completed' | 'aborted';

export interface JobPreview {
  id: number;
  name: string;
  status: JobStatus;
  bytes_transferred: number;
  packet_count: number;
  command_count: number;
  cut_segment_count: number;
  travel_segment_count: number;
  cut_distance_mm: number;
  travel_distance_mm: number;
  bbox_min_mm: [number, number] | null;
  bbox_max_mm: [number, number] | null;
  layers: JobLayer[];
  segments: VectorSegment[];
  segments_truncated: boolean;
}

export interface LaserTelemetry {
  mainboard_version: string | null;
  card_id_hex: string | null;
  machine_status: MachineStatusBits | null;
  bed_x_mm: number | null;
  bed_y_mm: number | null;
  pos_x_mm: number | null;
  pos_y_mm: number | null;
  pos_z_mm: number | null;
  total_open_time_s: number | null;
  total_work_time_s: number | null;
  tube1_firing_time_s: number | null;
  total_work_count: number | null;
  previous_job_time_ms: number | null;
  stored_files: number | null;
  flash_total_bytes: number | null;
  flash_free_bytes: number | null;
  total_travel_x_m: number | null;
  total_travel_y_m: number | null;
}

export interface TelemetrySnapshot {
  safety_mode: string;
  bridge_target: string;
  proxy_listen: string | null;
  lightburn_client_active: boolean;
  lightburn_client_peer: string | null;
  bridge_version: string | null;
  bridge_reachable: boolean;
  laser_up: boolean;
  ruida_magic_hex: string;
  connection_status: ConnectionStatus;
  last_error: string | null;
  polling_paused: boolean;
  poll_interval_ms: number;
  poll_count: number;
  poll_errors: number;
  dpi_jobs_completed: number;
  dpi_jobs_aborted: number;
  dpi_bytes_total: number;
  dpi_cut_distance_mm_total: number;
  last_updated: string | null;
  last_probe: BridgeProbeReport | null;
  laser: LaserTelemetry;
  active_job: JobPreview | null;
  recent_jobs: JobPreview[];
  registers: RegisterRow[];
  rtt_history: RttSample[];
  head_trail: TrailPoint[];
  events: ActivityEvent[];
}

export type WsMessage = {
  type: 'snapshot';
  data: TelemetrySnapshot;
};
