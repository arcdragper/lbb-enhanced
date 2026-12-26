export function formatDurationSecs(secs: number | null | undefined): string {
  if (secs == null) return '—';
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  return `${h.toLocaleString()}h ${String(m).padStart(2, '0')}m ${String(s).padStart(2, '0')}s`;
}

export function formatHours(secs: number | null | undefined): string {
  if (secs == null) return '—';
  return `${(secs / 3600).toFixed(1)} h`;
}

export function formatDurationMs(ms: number | null | undefined): string {
  if (ms == null) return '—';
  const totalSec = Math.floor(ms / 1000);
  const remMs = Math.floor(ms % 1000);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  if (h > 0) {
    return `${h}h ${String(m).padStart(2, '0')}m ${String(s).padStart(2, '0')}.${String(remMs).padStart(3, '0')}s`;
  }
  return `${m}m ${String(s).padStart(2, '0')}.${String(remMs).padStart(3, '0')}s`;
}

export function formatMiB(bytes: number | null | undefined): string {
  if (bytes == null) return '—';
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

export function formatKm(meters: number | null | undefined): string {
  if (meters == null) return '—';
  if (meters >= 1000) {
    return `${(meters / 1000).toFixed(2)} km`;
  }
  return `${meters.toLocaleString()} m`;
}

export function formatTimeShort(iso: string | null | undefined): string {
  if (!iso) return '—';
  const d = new Date(iso);
  return d.toLocaleTimeString([], {
    hour12: false,
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}
