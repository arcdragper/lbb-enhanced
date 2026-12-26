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
  bridge_version: string | null;
  ruida_magic_hex: string;
  connection_status: ConnectionStatus;
  last_error: string | null;
  polling_paused: boolean;
  poll_interval_ms: number;
  poll_count: number;
  last_updated: string | null;
  last_probe: BridgeProbeReport | null;
  laser: LaserTelemetry;
  registers: RegisterRow[];
  rtt_history: RttSample[];
  head_trail: TrailPoint[];
  events: ActivityEvent[];
}

export type WsMessage = {
  type: 'snapshot';
  data: TelemetrySnapshot;
};
