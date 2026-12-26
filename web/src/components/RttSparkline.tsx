import { Activity } from 'lucide-react';
import type { RttSample } from '../types';

interface RttSparklineProps {
  samples: RttSample[];
}

export function RttSparkline({ samples }: RttSparklineProps) {
  const values = samples.map((s) => s.avg_rtt_ms);
  const latest = values.length > 0 ? values[values.length - 1] : null;
  const avg = values.length > 0 ? values.reduce((a, b) => a + b, 0) / values.length : null;
  const max = values.length > 0 ? Math.max(...values) : null;
  const min = values.length > 0 ? Math.min(...values) : null;

  const w = 420;
  const h = 92;
  const padY = 10;
  const yCeiling = Math.max(15, (max ?? 10) * 1.25);

  const coords = values.map((v, idx) => {
    const x = values.length <= 1 ? w : (idx / (values.length - 1)) * w;
    const y = h - padY - (v / yCeiling) * (h - padY * 2);
    return { x, y };
  });

  const linePath =
    coords.length > 0
      ? coords.map((p, i) => `${i === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ')
      : '';

  const areaPath =
    coords.length > 1
      ? `${linePath} L${coords[coords.length - 1].x.toFixed(1)},${h} L${coords[0].x.toFixed(1)},${h} Z`
      : '';

  return (
    <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
      <div className="mb-2 flex items-center justify-between">
        <div className="flex items-center gap-2">
          <Activity className="h-4 w-4 text-cyan-400" />
          <h3 className="text-sm font-semibold text-slate-100">Bridge → Ruida Latency</h3>
        </div>
        <span className="font-mono-tabular text-xs font-semibold text-cyan-300">
          {latest != null ? `${latest.toFixed(2)} ms` : '—'}
        </span>
      </div>

      <div className="overflow-hidden rounded-lg border border-slate-800/70 bg-[#070a0f] px-2 pt-2">
        <svg viewBox={`0 0 ${w} ${h}`} className="block h-24 w-full">
          <defs>
            <linearGradient id="rttGrad" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="#22d3ee" stopOpacity="0.35" />
              <stop offset="100%" stopColor="#22d3ee" stopOpacity="0.02" />
            </linearGradient>
          </defs>
          {/* Baseline grid */}
          <line x1="0" y1={h / 2} x2={w} y2={h / 2} stroke="#1e293b" strokeDasharray="4 4" />
          {areaPath && <path d={areaPath} fill="url(#rttGrad)" />}
          {linePath && (
            <path
              d={linePath}
              fill="none"
              stroke="#22d3ee"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          )}
        </svg>
      </div>

      <div className="mt-2.5 grid grid-cols-3 gap-2 text-center font-mono-tabular text-xs">
        <div className="rounded-md bg-[#090d13] py-1.5">
          <div className="text-[10px] uppercase text-slate-500">Min</div>
          <div className="text-slate-200">{min != null ? `${min.toFixed(1)} ms` : '—'}</div>
        </div>
        <div className="rounded-md bg-[#090d13] py-1.5">
          <div className="text-[10px] uppercase text-slate-500">Avg</div>
          <div className="text-cyan-300">{avg != null ? `${avg.toFixed(1)} ms` : '—'}</div>
        </div>
        <div className="rounded-md bg-[#090d13] py-1.5">
          <div className="text-[10px] uppercase text-slate-500">Peak</div>
          <div className="text-amber-300">{max != null ? `${max.toFixed(1)} ms` : '—'}</div>
        </div>
      </div>
    </section>
  );
}
