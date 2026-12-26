import { Layers, Sparkles, Wind } from 'lucide-react';
import type { JobPreview } from '../types';

interface JobsPanelProps {
  activeJob: JobPreview | null;
  recentJobs: JobPreview[];
  selectedJobId: number | null;
  onSelectJob: (id: number | null) => void;
  proxyListen: string | null;
}

export function JobsPanel({
  activeJob,
  recentJobs,
  selectedJobId,
  onSelectJob,
  proxyListen,
}: JobsPanelProps) {
  const allJobs: JobPreview[] = activeJob ? [activeJob, ...recentJobs] : recentJobs;
  const focused =
    allJobs.find((j) => j.id === selectedJobId) ?? activeJob ?? recentJobs[0] ?? null;

  return (
    <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Layers className="h-4 w-4 text-amber-400" />
          <h3 className="text-sm font-semibold text-slate-100">
            Intercepted LightBurn Jobs (Passive .rd DPI)
          </h3>
        </div>
        {proxyListen ? (
          <span className="rounded-md border border-cyan-500/30 bg-cyan-500/10 px-2 py-0.5 font-mono-tabular text-[11px] text-cyan-300">
            Proxy TCP {proxyListen}
          </span>
        ) : (
          <span className="rounded-md border border-slate-800 bg-slate-900 px-2 py-0.5 font-mono-tabular text-[11px] text-slate-400">
            Monitor-only (enable --proxy-listen :5005 for live job DPI)
          </span>
        )}
      </div>

      {allJobs.length === 0 ? (
        <div className="rounded-lg border border-dashed border-slate-800 bg-[#090d13] px-4 py-6 text-center text-xs text-slate-400">
          <Sparkles className="mx-auto mb-2 h-5 w-5 text-slate-600" />
          <p className="font-medium text-slate-300">No LightBurn jobs captured in this session yet.</p>
          <p className="mt-1 text-slate-500">
            Point LightBurn Desktop&apos;s Bridge IP at the proxy port (<code className="text-slate-300">:5005</code>) to render live vector toolpaths, layer speeds/powers, and Loki job events automatically.
          </p>
        </div>
      ) : (
        <div className="space-y-3">
          {/* Job Selector Pills */}
          <div className="flex flex-wrap gap-1.5">
            {allJobs.map((j) => {
              const isSelected = focused?.id === j.id;
              return (
                <button
                  key={j.id}
                  onClick={() => onSelectJob(isSelected ? null : j.id)}
                  className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 font-mono-tabular text-xs transition ${
                    isSelected
                      ? 'border-amber-400/60 bg-amber-500/15 text-amber-200'
                      : 'border-slate-800 bg-[#090d13] text-slate-300 hover:border-slate-700'
                  }`}
                >
                  <span
                    className={`h-1.5 w-1.5 rounded-full ${
                      j.status === 'uploading'
                        ? 'bg-cyan-400 animate-pulse'
                        : j.status === 'completed'
                          ? 'bg-emerald-400'
                          : 'bg-rose-400'
                    }`}
                  />
                  <span>{j.name}</span>
                  <span className="text-slate-500">
                    {(j.cut_distance_mm / 1000).toFixed(2)}m
                  </span>
                </button>
              );
            })}
          </div>

          {/* Focused Job Summary + Layers */}
          {focused && (
            <div className="rounded-lg border border-slate-800/80 bg-[#090d13] p-3">
              <div className="mb-2.5 grid grid-cols-2 gap-2 font-mono-tabular text-xs sm:grid-cols-4">
                <div>
                  <div className="text-[10px] uppercase text-slate-500">Cut Path</div>
                  <div className="text-amber-300">
                    {(focused.cut_distance_mm / 1000).toFixed(2)} m ({focused.cut_segment_count} seg)
                  </div>
                </div>
                <div>
                  <div className="text-[10px] uppercase text-slate-500">Rapid Travel</div>
                  <div className="text-cyan-300">
                    {(focused.travel_distance_mm / 1000).toFixed(2)} m
                  </div>
                </div>
                <div>
                  <div className="text-[10px] uppercase text-slate-500">Payload</div>
                  <div className="text-slate-200">
                    {(focused.bytes_transferred / 1024).toFixed(1)} KiB ({focused.packet_count} pkts)
                  </div>
                </div>
                <div>
                  <div className="text-[10px] uppercase text-slate-500">Bounding Box</div>
                  <div className="text-slate-200">
                    {focused.bbox_min_mm && focused.bbox_max_mm
                      ? `${(focused.bbox_max_mm[0] - focused.bbox_min_mm[0]).toFixed(1)} × ${(focused.bbox_max_mm[1] - focused.bbox_min_mm[1]).toFixed(1)} mm`
                      : '—'}
                  </div>
                </div>
              </div>

              {focused.layers.length > 0 && (
                <div className="overflow-x-auto border-t border-slate-800/80 pt-2">
                  <table className="w-full text-left font-mono-tabular text-xs">
                    <thead>
                      <tr className="text-[10px] uppercase text-slate-500">
                        <th className="py-1 pr-3">Layer</th>
                        <th className="py-1 pr-3">Speed</th>
                        <th className="py-1 pr-3">Power (Min–Max)</th>
                        <th className="py-1">Air Assist</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-slate-800/50">
                      {focused.layers.map((l) => (
                        <tr key={l.index}>
                          <td className="py-1 pr-3">
                            <span className="inline-flex items-center gap-1.5 text-slate-200">
                              <span
                                className="h-2.5 w-2.5 rounded-sm"
                                style={{ backgroundColor: l.color }}
                              />
                              C{String(l.index).padStart(2, '0')}
                            </span>
                          </td>
                          <td className="py-1 pr-3 text-slate-200">
                            {l.speed_mm_s != null ? `${l.speed_mm_s.toFixed(1)} mm/s` : '—'}
                          </td>
                          <td className="py-1 pr-3 text-amber-300">
                            {l.min_power_pct != null || l.max_power_pct != null
                              ? `${l.min_power_pct ?? '—'}% – ${l.max_power_pct ?? '—'}%`
                              : '—'}
                          </td>
                          <td className="py-1">
                            {l.air_assist == null ? (
                              <span className="text-slate-500">—</span>
                            ) : l.air_assist ? (
                              <span className="inline-flex items-center gap-1 text-cyan-300">
                                <Wind className="h-3 w-3" /> ON
                              </span>
                            ) : (
                              <span className="text-slate-500">OFF</span>
                            )}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
