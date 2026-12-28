import { useEffect, useState } from 'react';
import {
  Clock,
  Cpu,
  Flame,
  Gauge,
  HardDrive,
  Link2,
  Pause,
  Play,
  Radio,
  RefreshCw,
  ShieldCheck,
  Terminal,
  Wifi,
  WifiOff,
} from 'lucide-react';
import { JobsPanel } from './components/JobsPanel';
import { LaserBedCanvas } from './components/LaserBedCanvas';
import { ProtocolInspector } from './components/ProtocolInspector';
import { RttSparkline } from './components/RttSparkline';
import type { TelemetrySnapshot, WsMessage } from './types';
import {
  formatDurationMs,
  formatDurationSecs,
  formatHours,
  formatKm,
  formatMiB,
  formatTimeShort,
} from './utils/format';

type Tab = 'overview' | 'protocol';

export default function App() {
  const [snapshot, setSnapshot] = useState<TelemetrySnapshot | null>(null);
  const [wsConnected, setWsConnected] = useState(false);
  const [activeTab, setActiveTab] = useState<Tab>('overview');
  const [tubeRatedHours, setTubeRatedHours] = useState<number>(2000);
  const [probeBusy, setProbeBusy] = useState(false);
  const [selectedJobId, setSelectedJobId] = useState<number | null>(null);

  useEffect(() => {
    let active = true;
    let ws: WebSocket | null = null;
    let reconnectTimer: number | undefined;

    fetch('/api/snapshot')
      .then((r) => r.json())
      .then((data: TelemetrySnapshot) => {
        if (active) setSnapshot(data);
      })
      .catch(() => {});

    const connectWs = () => {
      if (!active) return;
      const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
      ws = new WebSocket(`${proto}//${window.location.host}/ws`);
      ws.onopen = () => {
        if (active) setWsConnected(true);
      };
      ws.onmessage = (evt) => {
        try {
          const msg = JSON.parse(evt.data) as WsMessage;
          if (msg.type === 'snapshot' && active) {
            setSnapshot(msg.data);
          }
        } catch {
          // ignore malformed messages
        }
      };
      ws.onclose = () => {
        if (active) {
          setWsConnected(false);
          reconnectTimer = window.setTimeout(connectWs, 1500);
        }
      };
    };

    connectWs();
    return () => {
      active = false;
      if (reconnectTimer) window.clearTimeout(reconnectTimer);
      ws?.close();
    };
  }, []);

  const togglePolling = async () => {
    if (!snapshot) return;
    const endpoint = snapshot.polling_paused ? '/api/polling/resume' : '/api/polling/pause';
    const res = await fetch(endpoint, { method: 'POST' });
    if (res.ok) setSnapshot((await res.json()) as TelemetrySnapshot);
  };

  const triggerRefresh = async () => {
    await fetch('/api/polling/refresh', { method: 'POST' });
  };

  const updateInterval = async (interval_ms: number) => {
    const res = await fetch('/api/polling/interval', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ interval_ms }),
    });
    if (res.ok) setSnapshot((await res.json()) as TelemetrySnapshot);
  };

  const triggerPingProbe = async () => {
    setProbeBusy(true);
    try {
      await fetch('/api/probe');
    } finally {
      setProbeBusy(false);
    }
  };

  const laser = snapshot?.laser;
  const tubeHours = laser?.tube1_firing_time_s != null ? laser.tube1_firing_time_s / 3600 : null;
  const tubePct = tubeHours != null ? Math.min(100, (tubeHours / tubeRatedHours) * 100) : 0;
  const dutyPct =
    laser?.tube1_firing_time_s != null && laser?.total_work_time_s && laser.total_work_time_s > 0
      ? (laser.tube1_firing_time_s / laser.total_work_time_s) * 100
      : null;

  const flashUsedBytes =
    laser?.flash_total_bytes != null && laser?.flash_free_bytes != null
      ? Math.max(0, laser.flash_total_bytes - laser.flash_free_bytes)
      : null;
  const flashPct =
    flashUsedBytes != null && laser?.flash_total_bytes && laser.flash_total_bytes > 0
      ? Math.min(100, (flashUsedBytes / laser.flash_total_bytes) * 100)
      : 0;

  const connStatus = snapshot?.connection_status ?? 'connecting';
  const statusPillLabel =
    connStatus === 'connected'
      ? 'LASER ONLINE'
      : connStatus === 'paused'
        ? 'PAUSED'
        : snapshot?.bridge_reachable && !snapshot?.laser_up
          ? 'LASER OFF · BRIDGE OK'
          : connStatus.toUpperCase();

  const displayedJob =
    snapshot?.active_job ??
    snapshot?.recent_jobs.find((j) => j.id === selectedJobId) ??
    snapshot?.recent_jobs[0] ??
    null;

  const safetyMode = snapshot?.safety_mode ?? 'read-only';
  const isPassthrough =
    safetyMode === 'proxy-passthrough' || safetyMode === 'direct-passthrough';
  const safetyBadgeLabel =
    safetyMode === 'direct-passthrough'
      ? 'DIRECT BRIDGE · PASSTHROUGH'
      : safetyMode === 'direct-read-only'
        ? 'DIRECT UDP · READ-ONLY'
        : safetyMode === 'proxy-passthrough'
          ? 'PROXY PASSTHROUGH'
          : 'READ-ONLY SAFE';
  const isDirectMode =
    safetyMode === 'direct-passthrough' || safetyMode === 'direct-read-only';

  return (
    <div className="min-h-screen bg-[#090c10] text-slate-100">
      {/* Top Industrial Header Bar */}
      <header className="sticky top-0 z-20 border-b border-slate-800/90 bg-[#0b0f15]/95 backdrop-blur">
        <div className="mx-auto flex max-w-7xl flex-wrap items-center justify-between gap-3 px-4 py-3">
          <div className="flex items-center gap-3">
            <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-gradient-to-br from-amber-500/20 to-rose-500/20 text-amber-400 ring-1 ring-amber-500/35">
              <Flame className="h-5 w-5" />
            </div>
            <div>
              <div className="flex flex-wrap items-center gap-2">
                <h1 className="text-base font-bold tracking-tight text-white">lbb-enhanced</h1>
                <span
                  className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 font-mono-tabular text-[11px] font-semibold ${
                    isPassthrough
                      ? 'border-cyan-500/40 bg-cyan-500/10 text-cyan-300'
                      : 'border-emerald-500/40 bg-emerald-500/10 text-emerald-300'
                  }`}
                >
                  <ShieldCheck className="h-3.5 w-3.5" />
                  {safetyBadgeLabel}
                </span>
                {snapshot?.lightburn_client_active && (
                  <span className="inline-flex items-center gap-1 rounded-full border border-amber-400/50 bg-amber-500/15 px-2 py-0.5 font-mono-tabular text-[11px] font-semibold text-amber-200 animate-pulse">
                    <Link2 className="h-3.5 w-3.5" />
                    LIGHTBURN ACTIVE ({snapshot.lightburn_client_peer})
                  </span>
                )}
              </div>
              <p className="font-mono-tabular text-xs text-slate-400">
                {isDirectMode ? 'Ruida ' : 'Bridge '}
                {snapshot?.bridge_target ?? '…'}
                {snapshot?.bridge_version ? ` (v${snapshot.bridge_version})` : ''} ·{' '}
                {laser?.mainboard_version ?? 'Waiting for Ruida…'}
                {laser?.card_id_hex ? ` [${laser.card_id_hex}]` : ''}
              </p>
            </div>
          </div>

          {/* Right Controls */}
          <div className="flex flex-wrap items-center gap-2">
            <span
              className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1.5 font-mono-tabular text-xs ${
                connStatus === 'connected'
                  ? 'border-emerald-500/30 bg-emerald-500/10 text-emerald-300'
                  : connStatus === 'paused' || (snapshot?.bridge_reachable && !snapshot?.laser_up)
                    ? 'border-amber-500/30 bg-amber-500/10 text-amber-300'
                    : connStatus === 'error'
                      ? 'border-rose-500/30 bg-rose-500/10 text-rose-300'
                      : 'border-slate-700 bg-slate-800/80 text-slate-300'
              }`}
            >
              {wsConnected && (connStatus !== 'error' || snapshot?.bridge_reachable) ? (
                <Wifi className="h-3.5 w-3.5" />
              ) : (
                <WifiOff className="h-3.5 w-3.5" />
              )}
              {statusPillLabel}
            </span>

            <select
              aria-label="Poll interval"
              value={snapshot?.poll_interval_ms ?? 2000}
              onChange={(e) => updateInterval(Number(e.target.value))}
              className="rounded-md border border-slate-700 bg-[#0f1520] px-2 py-1.5 font-mono-tabular text-xs text-slate-200 focus:border-amber-400 focus:outline-none"
            >
              <option value={500}>500 ms</option>
              <option value={1500}>1.5 s</option>
              <option value={2000}>2.0 s</option>
              <option value={5000}>5.0 s</option>
            </select>

            <button
              onClick={togglePolling}
              className={`inline-flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs font-semibold transition ${
                snapshot?.polling_paused
                  ? 'border-emerald-500/40 bg-emerald-500/15 text-emerald-200 hover:bg-emerald-500/25'
                  : 'border-amber-500/40 bg-amber-500/15 text-amber-200 hover:bg-amber-500/25'
              }`}
              title="Pause polling whenever you want LightBurn Desktop to have exclusive access to TCP :5005"
            >
              {snapshot?.polling_paused ? (
                <>
                  <Play className="h-3.5 w-3.5" /> Resume
                </>
              ) : (
                <>
                  <Pause className="h-3.5 w-3.5" /> Pause
                </>
              )}
            </button>

            <button
              onClick={triggerRefresh}
              className="inline-flex items-center gap-1.5 rounded-md border border-slate-700 bg-slate-800/80 px-2.5 py-1.5 text-xs font-medium text-slate-200 transition hover:border-slate-600 hover:bg-slate-800"
            >
              <RefreshCw className="h-3.5 w-3.5" /> Refresh
            </button>

            <button
              onClick={triggerPingProbe}
              disabled={probeBusy}
              className="inline-flex items-center gap-1.5 rounded-md border border-cyan-500/35 bg-cyan-500/10 px-2.5 py-1.5 text-xs font-medium text-cyan-200 transition hover:bg-cyan-500/20 disabled:opacity-50"
              title="Zero-laser-traffic TCP :5005 'P' bridge ping probe"
            >
              <Radio className="h-3.5 w-3.5" /> Ping &apos;P&apos;
            </button>
          </div>
        </div>

        {/* Navigation Tabs */}
        <div className="mx-auto flex max-w-7xl items-center justify-between px-4">
          <div className="flex gap-1">
            <button
              onClick={() => setActiveTab('overview')}
              className={`inline-flex items-center gap-1.5 border-b-2 px-3 py-2 text-xs font-semibold transition ${
                activeTab === 'overview'
                  ? 'border-amber-400 text-amber-300'
                  : 'border-transparent text-slate-400 hover:text-slate-200'
              }`}
            >
              <Gauge className="h-3.5 w-3.5" /> Overview &amp; Live Bed
            </button>
            <button
              onClick={() => setActiveTab('protocol')}
              className={`inline-flex items-center gap-1.5 border-b-2 px-3 py-2 text-xs font-semibold transition ${
                activeTab === 'protocol'
                  ? 'border-amber-400 text-amber-300'
                  : 'border-transparent text-slate-400 hover:text-slate-200'
              }`}
            >
              <Terminal className="h-3.5 w-3.5" /> Protocol Inspector (
              {snapshot?.registers.length ?? 0})
            </button>
          </div>

          <div className="hidden font-mono-tabular text-[11px] text-slate-500 sm:block">
            Polls: {snapshot?.poll_count ?? 0} · Jobs DPI: {snapshot?.dpi_jobs_completed ?? 0} ·
            Updated: {formatTimeShort(snapshot?.last_updated)}
          </div>
        </div>
      </header>

      {/* Main Content */}
      <main className="mx-auto max-w-7xl px-4 py-5">
        {snapshot?.last_error && (
          <div
            className={`mb-4 rounded-lg border px-4 py-2.5 text-xs ${
              snapshot.bridge_reachable && !snapshot.laser_up
                ? 'border-amber-500/35 bg-amber-500/10 text-amber-200'
                : 'border-rose-500/40 bg-rose-500/10 text-rose-200'
            }`}
          >
            <strong>
              {snapshot.bridge_reachable && !snapshot.laser_up
                ? 'Laser controller powered off (bridge reachable):'
                : 'Bridge warning:'}
            </strong>{' '}
            {snapshot.last_error}
          </div>
        )}

        {activeTab === 'overview' ? (
          <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
            {/* Left 8 cols: Live Laser Bed + Intercepted Jobs + Recent Events */}
            <div className="space-y-4 lg:col-span-8">
              <LaserBedCanvas
                laser={
                  laser ?? {
                    mainboard_version: null,
                    card_id_hex: null,
                    machine_status: null,
                    bed_x_mm: null,
                    bed_y_mm: null,
                    pos_x_mm: null,
                    pos_y_mm: null,
                    pos_z_mm: null,
                    total_open_time_s: null,
                    total_work_time_s: null,
                    tube1_firing_time_s: null,
                    total_work_count: null,
                    previous_job_time_ms: null,
                    stored_files: null,
                    flash_total_bytes: null,
                    flash_free_bytes: null,
                    total_travel_x_m: null,
                    total_travel_y_m: null,
                  }
                }
                trail={snapshot?.head_trail ?? []}
                jobPreview={displayedJob}
              />

              <JobsPanel
                activeJob={snapshot?.active_job ?? null}
                recentJobs={snapshot?.recent_jobs ?? []}
                selectedJobId={selectedJobId}
                onSelectJob={setSelectedJobId}
                proxyListen={snapshot?.proxy_listen ?? null}
              />

              {/* Compact Event Feed */}
              <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
                <div className="mb-2 flex items-center justify-between">
                  <h3 className="text-sm font-semibold text-slate-100">Live Activity Log</h3>
                  <button
                    onClick={() => setActiveTab('protocol')}
                    className="text-xs text-amber-400 hover:underline"
                  >
                    Open Protocol Inspector →
                  </button>
                </div>
                <div className="space-y-1 font-mono-tabular text-xs">
                  {(snapshot?.events ?? []).slice(0, 6).map((ev, i) => (
                    <div
                      key={`${ev.ts}-${i}`}
                      className="flex items-center gap-2.5 rounded bg-[#090d13] px-2.5 py-1.5"
                    >
                      <span className="text-slate-500">{formatTimeShort(ev.ts)}</span>
                      <span
                        className={`rounded px-1.5 py-0.5 text-[10px] font-semibold uppercase ${
                          ev.level === 'ok'
                            ? 'bg-emerald-500/15 text-emerald-300'
                            : ev.level === 'warn'
                              ? 'bg-amber-500/15 text-amber-300'
                              : ev.level === 'error'
                                ? 'bg-rose-500/15 text-rose-300'
                                : 'bg-cyan-500/15 text-cyan-300'
                        }`}
                      >
                        {ev.level}
                      </span>
                      <span className="truncate font-sans text-slate-300">{ev.message}</span>
                    </div>
                  ))}
                </div>
              </section>
            </div>

            {/* Right 4 cols: Tube Life, Utilization, Flash, Odometers, Latency */}
            <div className="space-y-4 lg:col-span-4">
              {/* Tube 1 Lifetime */}
              <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
                <div className="mb-2 flex items-center justify-between">
                  <div className="flex items-center gap-2">
                    <Flame className="h-4 w-4 text-amber-400" />
                    <h3 className="text-sm font-semibold text-slate-100">Tube 1 Firing Life</h3>
                  </div>
                  <select
                    aria-label="Tube rated hours"
                    value={tubeRatedHours}
                    onChange={(e) => setTubeRatedHours(Number(e.target.value))}
                    className="rounded border border-slate-800 bg-[#090d13] px-1.5 py-0.5 font-mono-tabular text-[11px] text-slate-300"
                  >
                    <option value={1500}>/ 1,500 h</option>
                    <option value={2000}>/ 2,000 h</option>
                    <option value={4000}>/ 4,000 h</option>
                    <option value={10000}>/ 10,000 h</option>
                  </select>
                </div>

                <div className="flex items-baseline justify-between">
                  <div className="font-mono-tabular text-2xl font-bold text-amber-300">
                    {formatHours(laser?.tube1_firing_time_s)}
                  </div>
                  <div className="font-mono-tabular text-xs text-slate-400">
                    {tubePct.toFixed(1)}% of rated
                  </div>
                </div>

                <div className="mt-2.5 h-2 w-full overflow-hidden rounded-full bg-slate-800">
                  <div
                    className="h-full rounded-full bg-gradient-to-r from-amber-500 to-rose-500 transition-all"
                    style={{ width: `${tubePct}%` }}
                  />
                </div>

                <div className="mt-2.5 flex justify-between font-mono-tabular text-xs text-slate-400">
                  <span>{formatDurationSecs(laser?.tube1_firing_time_s)}</span>
                  <span>Duty: {dutyPct != null ? `${dutyPct.toFixed(1)}%` : '—'}</span>
                </div>
              </section>

              {/* Utilization & Jobs */}
              <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
                <div className="mb-3 flex items-center gap-2">
                  <Clock className="h-4 w-4 text-emerald-400" />
                  <h3 className="text-sm font-semibold text-slate-100">Machine Utilization</h3>
                </div>
                <dl className="space-y-2 text-xs">
                  <div className="flex items-center justify-between rounded bg-[#090d13] px-2.5 py-1.5">
                    <dt className="text-slate-400">Total Jobs Completed</dt>
                    <dd className="font-mono-tabular text-sm font-semibold text-white">
                      {laser?.total_work_count != null
                        ? laser.total_work_count.toLocaleString()
                        : '—'}
                    </dd>
                  </div>
                  <div className="flex items-center justify-between rounded bg-[#090d13] px-2.5 py-1.5">
                    <dt className="text-slate-400">Previous Job Duration</dt>
                    <dd className="font-mono-tabular font-semibold text-emerald-300">
                      {formatDurationMs(laser?.previous_job_time_ms)}
                    </dd>
                  </div>
                  <div className="flex items-center justify-between rounded bg-[#090d13] px-2.5 py-1.5">
                    <dt className="text-slate-400">Total Work Time</dt>
                    <dd className="font-mono-tabular text-slate-200">
                      {formatDurationSecs(laser?.total_work_time_s)}
                    </dd>
                  </div>
                  <div className="flex items-center justify-between rounded bg-[#090d13] px-2.5 py-1.5">
                    <dt className="text-slate-400">Total Power-On Time</dt>
                    <dd className="font-mono-tabular text-slate-200">
                      {formatDurationSecs(laser?.total_open_time_s)}
                    </dd>
                  </div>
                </dl>
              </section>

              {/* Controller Flash & Odometers */}
              <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
                <div className="mb-2.5 flex items-center justify-between">
                  <div className="flex items-center gap-2">
                    <HardDrive className="h-4 w-4 text-violet-400" />
                    <h3 className="text-sm font-semibold text-slate-100">
                      Controller Flash &amp; Odometers
                    </h3>
                  </div>
                  <span className="font-mono-tabular text-xs text-slate-400">
                    {laser?.stored_files ?? '—'} files
                  </span>
                </div>

                <div className="mb-1 flex justify-between font-mono-tabular text-xs text-slate-400">
                  <span>Used: {formatMiB(flashUsedBytes)}</span>
                  <span>Free: {formatMiB(laser?.flash_free_bytes)}</span>
                </div>
                <div className="h-2 w-full overflow-hidden rounded-full bg-slate-800">
                  <div
                    className="h-full rounded-full bg-violet-400 transition-all"
                    style={{ width: `${flashPct}%` }}
                  />
                </div>

                <div className="mt-3 grid grid-cols-2 gap-2">
                  <div className="rounded-lg border border-slate-800/80 bg-[#090d13] p-2.5">
                    <div className="flex items-center gap-1 text-[11px] uppercase text-slate-500">
                      <Cpu className="h-3 w-3" /> X Odometer
                    </div>
                    <div className="mt-0.5 font-mono-tabular text-base font-semibold text-slate-100">
                      {formatKm(laser?.total_travel_x_m)}
                    </div>
                  </div>
                  <div className="rounded-lg border border-slate-800/80 bg-[#090d13] p-2.5">
                    <div className="flex items-center gap-1 text-[11px] uppercase text-slate-500">
                      <Cpu className="h-3 w-3" /> Y Odometer
                    </div>
                    <div className="mt-0.5 font-mono-tabular text-base font-semibold text-slate-100">
                      {formatKm(laser?.total_travel_y_m)}
                    </div>
                  </div>
                </div>
              </section>

              {/* Latency Sparkline */}
              <RttSparkline samples={snapshot?.rtt_history ?? []} />
            </div>
          </div>
        ) : (
          <ProtocolInspector
            registers={snapshot?.registers ?? []}
            events={snapshot?.events ?? []}
            magicHex={snapshot?.ruida_magic_hex ?? '0x88'}
          />
        )}
      </main>
    </div>
  );
}
