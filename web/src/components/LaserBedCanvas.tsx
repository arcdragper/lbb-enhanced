import { useState } from 'react';
import { Crosshair, Eye, EyeOff, Maximize2 } from 'lucide-react';
import type { JobPreview, LaserTelemetry, TrailPoint } from '../types';

interface LaserBedCanvasProps {
  laser: LaserTelemetry;
  trail: TrailPoint[];
  jobPreview: JobPreview | null;
}

export function LaserBedCanvas({ laser, trail, jobPreview }: LaserBedCanvasProps) {
  const [showTravels, setShowTravels] = useState(true);

  const bedW = laser.bed_x_mm && laser.bed_x_mm > 0 ? laser.bed_x_mm : 900;
  const bedH = laser.bed_y_mm && laser.bed_y_mm > 0 ? laser.bed_y_mm : 600;

  const hasPos = laser.pos_x_mm != null && laser.pos_y_mm != null;
  const posX = Math.max(0, Math.min(bedW, laser.pos_x_mm ?? 0));
  const posY = Math.max(0, Math.min(bedH, laser.pos_y_mm ?? 0));

  // SVG coordinate margins for top/left millimeter rulers
  const padLeft = 46;
  const padTop = 32;
  const padRight = 18;
  const padBottom = 18;
  const vbW = bedW + padLeft + padRight;
  const vbH = bedH + padTop + padBottom;

  const minorStep = 50;
  const majorStep = 100;

  const xLines: number[] = [];
  for (let x = 0; x <= bedW; x += minorStep) xLines.push(x);
  const yLines: number[] = [];
  for (let y = 0; y <= bedH; y += minorStep) yLines.push(y);

  const status = laser.machine_status;
  const stateLabel = !status
    ? 'AWAITING TELEMETRY'
    : status.job_running
      ? status.is_paused
        ? 'PAUSED / HOLD'
        : 'RUNNING'
      : status.is_moving
        ? 'MOVING'
        : 'IDLE / READY';

  const stateClasses = !status
    ? 'bg-slate-800/80 text-slate-300 border-slate-700'
    : status.job_running
      ? status.is_paused
        ? 'bg-amber-500/15 text-amber-300 border-amber-500/40'
        : 'bg-rose-500/15 text-rose-300 border-rose-500/40'
      : 'bg-emerald-500/15 text-emerald-300 border-emerald-500/40';

  const headColor = status?.job_running && !status.is_paused ? '#fb7185' : '#f59e0b';

  const trailPointsAttr = trail
    .map(
      (pt) =>
        `${(padLeft + Math.max(0, Math.min(bedW, pt.x_mm))).toFixed(1)},${(padTop + Math.max(0, Math.min(bedH, pt.y_mm))).toFixed(1)}`
    )
    .join(' ');

  const bboxMin = jobPreview?.bbox_min_mm;
  const bboxMax = jobPreview?.bbox_max_mm;

  return (
    <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2.5">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-amber-500/10 text-amber-400 ring-1 ring-amber-500/25">
            <Crosshair className="h-4 w-4" />
          </div>
          <div>
            <h2 className="text-sm font-semibold tracking-wide text-slate-100">
              Live Laser Workbed
            </h2>
            <p className="font-mono-tabular text-xs text-slate-400">
              {bedW.toFixed(0)} × {bedH.toFixed(0)} mm · Ruida Absolute Coordinates
              {jobPreview ? ` · Overlay: ${jobPreview.name}` : ''}
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {jobPreview && (
            <button
              onClick={() => setShowTravels((v) => !v)}
              className="inline-flex items-center gap-1 rounded-md border border-slate-700 bg-slate-900 px-2 py-1 font-mono-tabular text-[11px] text-slate-300 hover:border-slate-600"
              title="Toggle rapid travel lines on vector overlay"
            >
              {showTravels ? <Eye className="h-3 w-3" /> : <EyeOff className="h-3 w-3" />}
              Travels
            </button>
          )}
          <span
            className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 font-mono-tabular text-xs font-semibold tracking-wider ${stateClasses}`}
          >
            <span
              className={`h-1.5 w-1.5 rounded-full ${
                status?.job_running
                  ? status.is_paused
                    ? 'bg-amber-400'
                    : 'bg-rose-400 animate-pulse'
                  : 'bg-emerald-400'
              }`}
            />
            {stateLabel}
          </span>
          {status && (
            <span className="rounded-md border border-slate-800 bg-slate-900/90 px-2 py-1 font-mono-tabular text-[11px] text-slate-400">
              0x0200 = 0x{status.raw.toString(16).toUpperCase().padStart(8, '0')}
            </span>
          )}
        </div>
      </div>

      {/* Precision SVG Bed */}
      <div className="relative overflow-hidden rounded-lg border border-slate-800/80 bg-[#070a0f]">
        <svg
          viewBox={`0 0 ${vbW} ${vbH}`}
          className="block h-auto w-full select-none"
          role="img"
          aria-label="Live laser bed and head position"
        >
          <defs>
            <radialGradient id="headGlow" cx="50%" cy="50%" r="50%">
              <stop offset="0%" stopColor={headColor} stopOpacity="0.6" />
              <stop offset="100%" stopColor={headColor} stopOpacity="0" />
            </radialGradient>
          </defs>

          <rect x="0" y="0" width={vbW} height={vbH} fill="#070a0f" />

          {/* Bed surface */}
          <rect
            x={padLeft}
            y={padTop}
            width={bedW}
            height={bedH}
            fill="#0b1018"
            stroke="#334155"
            strokeWidth="2"
          />

          {/* Vertical gridlines & X ruler ticks */}
          {xLines.map((x) => {
            const major = x % majorStep === 0;
            const gx = padLeft + x;
            return (
              <g key={`x-${x}`}>
                <line
                  x1={gx}
                  y1={padTop}
                  x2={gx}
                  y2={padTop + bedH}
                  stroke={major ? '#1e293b' : '#111827'}
                  strokeWidth={major ? 1.5 : 1}
                />
                {major && (
                  <text
                    x={gx}
                    y={padTop - 9}
                    textAnchor="middle"
                    fill="#64748b"
                    fontSize="14"
                    fontFamily="ui-monospace, monospace"
                  >
                    {x}
                  </text>
                )}
              </g>
            );
          })}

          {/* Horizontal gridlines & Y ruler ticks */}
          {yLines.map((y) => {
            const major = y % majorStep === 0;
            const gy = padTop + y;
            return (
              <g key={`y-${y}`}>
                <line
                  x1={padLeft}
                  y1={gy}
                  x2={padLeft + bedW}
                  y2={gy}
                  stroke={major ? '#1e293b' : '#111827'}
                  strokeWidth={major ? 1.5 : 1}
                />
                {major && (
                  <text
                    x={padLeft - 8}
                    y={gy + 5}
                    textAnchor="end"
                    fill="#64748b"
                    fontSize="14"
                    fontFamily="ui-monospace, monospace"
                  >
                    {y}
                  </text>
                )}
              </g>
            );
          })}

          {/* Decoded .rd Job Toolpath Overlay */}
          {jobPreview && (
            <g>
              {bboxMin && bboxMax && (
                <rect
                  x={padLeft + Math.max(0, bboxMin[0])}
                  y={padTop + Math.max(0, bboxMin[1])}
                  width={Math.max(0, bboxMax[0] - bboxMin[0])}
                  height={Math.max(0, bboxMax[1] - bboxMin[1])}
                  fill="#f59e0b"
                  fillOpacity="0.04"
                  stroke="#f59e0b"
                  strokeOpacity="0.45"
                  strokeWidth="1.5"
                  strokeDasharray="8 5"
                />
              )}
              {jobPreview.segments.map((seg, i) => {
                if (!seg.cut && !showTravels) return null;
                return (
                  <line
                    key={i}
                    x1={padLeft + seg.x1}
                    y1={padTop + seg.y1}
                    x2={padLeft + seg.x2}
                    y2={padTop + seg.y2}
                    stroke={seg.cut ? seg.color : '#38bdf8'}
                    strokeOpacity={seg.cut ? 0.92 : 0.35}
                    strokeWidth={seg.cut ? 2.2 : 1.1}
                    strokeDasharray={seg.cut ? undefined : '4 4'}
                    strokeLinecap="round"
                  />
                );
              })}
            </g>
          )}

          {/* Recent head trail */}
          {trail.length > 1 && (
            <polyline
              points={trailPointsAttr}
              fill="none"
              stroke="#38bdf8"
              strokeOpacity="0.65"
              strokeWidth="3"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          )}

          {/* Crosshairs + Laser Head Reticle */}
          {hasPos && (
            <g>
              <line
                x1={padLeft + posX}
                y1={padTop}
                x2={padLeft + posX}
                y2={padTop + bedH}
                stroke={headColor}
                strokeOpacity="0.32"
                strokeWidth="1.5"
                strokeDasharray="6 6"
              />
              <line
                x1={padLeft}
                y1={padTop + posY}
                x2={padLeft + bedW}
                y2={padTop + posY}
                stroke={headColor}
                strokeOpacity="0.32"
                strokeWidth="1.5"
                strokeDasharray="6 6"
              />
              <circle cx={padLeft + posX} cy={padTop + posY} r="32" fill="url(#headGlow)" />
              <circle
                cx={padLeft + posX}
                cy={padTop + posY}
                r="14"
                fill="none"
                stroke={headColor}
                strokeWidth="2"
                className="head-pulse"
              />
              <circle
                cx={padLeft + posX}
                cy={padTop + posY}
                r="11"
                fill="#0b1018"
                stroke={headColor}
                strokeWidth="3"
              />
              <circle cx={padLeft + posX} cy={padTop + posY} r="4" fill={headColor} />
            </g>
          )}
        </svg>
      </div>

      {/* Coordinate HUD strip */}
      <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-4">
        <div className="rounded-lg border border-slate-800/80 bg-[#090d13] px-3 py-2">
          <div className="text-[11px] uppercase tracking-wider text-slate-500">Axis X</div>
          <div className="font-mono-tabular text-base font-semibold text-amber-300">
            {laser.pos_x_mm != null ? `${laser.pos_x_mm.toFixed(3)} mm` : '—'}
          </div>
        </div>
        <div className="rounded-lg border border-slate-800/80 bg-[#090d13] px-3 py-2">
          <div className="text-[11px] uppercase tracking-wider text-slate-500">Axis Y</div>
          <div className="font-mono-tabular text-base font-semibold text-amber-300">
            {laser.pos_y_mm != null ? `${laser.pos_y_mm.toFixed(3)} mm` : '—'}
          </div>
        </div>
        <div className="rounded-lg border border-slate-800/80 bg-[#090d13] px-3 py-2">
          <div className="text-[11px] uppercase tracking-wider text-slate-500">Axis Z</div>
          <div className="font-mono-tabular text-base font-semibold text-slate-200">
            {laser.pos_z_mm != null
              ? laser.pos_z_mm >= 2999.9
                ? 'Unassigned (3000)'
                : `${laser.pos_z_mm.toFixed(3)} mm`
              : '—'}
          </div>
        </div>
        <div className="rounded-lg border border-slate-800/80 bg-[#090d13] px-3 py-2">
          <div className="flex items-center gap-1 text-[11px] uppercase tracking-wider text-slate-500">
            <Maximize2 className="h-3 w-3" /> Bed Envelope
          </div>
          <div className="font-mono-tabular text-base font-semibold text-cyan-300">
            {bedW.toFixed(0)} × {bedH.toFixed(0)} mm
          </div>
        </div>
      </div>
    </section>
  );
}
