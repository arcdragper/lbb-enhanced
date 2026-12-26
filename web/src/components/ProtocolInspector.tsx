import { CheckCircle2, Terminal, XCircle } from 'lucide-react';
import type { ActivityEvent, RegisterRow } from '../types';
import { formatTimeShort } from '../utils/format';

interface ProtocolInspectorProps {
  registers: RegisterRow[];
  events: ActivityEvent[];
  magicHex: string;
}

export function ProtocolInspector({ registers, events, magicHex }: ProtocolInspectorProps) {
  return (
    <div className="space-y-4">
      <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Terminal className="h-4 w-4 text-amber-400" />
            <h2 className="text-sm font-semibold text-slate-100">
              Live Ruida Read-Only Registers (<code className="text-amber-300">0xDA 0x00</code>)
            </h2>
          </div>
          <span className="rounded-md border border-slate-800 bg-slate-900 px-2.5 py-1 font-mono-tabular text-xs text-slate-400">
            Swizzle Magic: <strong className="text-slate-200">{magicHex}</strong> ·{' '}
            {registers.length} registers
          </span>
        </div>

        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-slate-800 text-[11px] uppercase tracking-wider text-slate-400">
                <th className="py-2 pr-3">Addr</th>
                <th className="py-2 pr-3">Register</th>
                <th className="py-2 pr-3">Decoded Value</th>
                <th className="py-2 pr-3">ACK</th>
                <th className="py-2 pr-3">RTT</th>
                <th className="py-2 pr-3">Unswizzled (Plain)</th>
                <th className="py-2">Wire (Swizzled)</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-800/60 font-mono-tabular">
              {registers.map((r) => (
                <tr key={r.id} className="hover:bg-slate-800/30">
                  <td className="py-2 pr-3 text-amber-300">{r.address_hex}</td>
                  <td className="py-2 pr-3 font-sans font-medium text-slate-200">{r.label}</td>
                  <td className="py-2 pr-3 text-slate-100">{r.display_value}</td>
                  <td className="py-2 pr-3">
                    <span className="inline-flex items-center gap-1">
                      {r.ack_ok ? (
                        <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />
                      ) : (
                        <XCircle className="h-3.5 w-3.5 text-rose-400" />
                      )}
                      <span className={r.ack_ok ? 'text-emerald-300' : 'text-rose-300'}>
                        {r.ack_hex ?? 'none'}
                      </span>
                    </span>
                  </td>
                  <td className="py-2 pr-3 text-cyan-300">{r.rtt_ms.toFixed(1)} ms</td>
                  <td className="py-2 pr-3 text-[11px] text-slate-400">{r.plain_hex}</td>
                  <td className="py-2 text-[11px] text-slate-500">{r.wire_hex}</td>
                </tr>
              ))}
              {registers.length === 0 && (
                <tr>
                  <td colSpan={7} className="py-8 text-center font-sans text-slate-500">
                    No register reads yet — click Refresh or Resume Polling.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </section>

      <section className="rounded-xl border border-slate-800/90 bg-[#0d1117] p-4 shadow-lg shadow-black/30">
        <h3 className="mb-2.5 text-sm font-semibold text-slate-100">Session Event Stream</h3>
        <div className="max-h-64 space-y-1.5 overflow-y-auto font-mono-tabular text-xs">
          {events.map((ev, idx) => (
            <div
              key={`${ev.ts}-${idx}`}
              className="flex items-start gap-2.5 rounded-md border border-slate-800/60 bg-[#090d13] px-2.5 py-1.5"
            >
              <span className="shrink-0 text-slate-500">{formatTimeShort(ev.ts)}</span>
              <span
                className={`shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold uppercase ${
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
              <span className="font-sans text-slate-200">{ev.message}</span>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
