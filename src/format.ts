import type { SpeedUnit } from "./types";

export function formatSpeed(bps: number, unit: SpeedUnit = "bytes"): string {
  const safe = Math.max(0, Number.isFinite(bps) ? bps : 0);
  if (unit === "bits") {
    const bits = safe * 8;
    if (bits >= 1_000_000_000) return `${(bits / 1_000_000_000).toFixed(2)} Gb/s`;
    if (bits >= 1_000_000) return `${(bits / 1_000_000).toFixed(bits >= 100_000_000 ? 0 : 1)} Mb/s`;
    if (bits >= 1_000) return `${(bits / 1_000).toFixed(bits >= 100_000 ? 0 : 1)} Kb/s`;
    return `${Math.round(bits)} b/s`;
  }
  if (safe >= 1_073_741_824) return `${(safe / 1_073_741_824).toFixed(2)} GB/s`;
  if (safe >= 1_048_576) return `${(safe / 1_048_576).toFixed(safe >= 104_857_600 ? 0 : 2)} MB/s`;
  if (safe >= 1_024) return `${(safe / 1_024).toFixed(safe >= 102_400 ? 0 : 1)} KB/s`;
  return `${Math.round(safe)} B/s`;
}

export function formatBytes(bytes: number): string {
  const safe = Math.max(0, Number.isFinite(bytes) ? bytes : 0);
  if (safe >= 1_099_511_627_776) return `${(safe / 1_099_511_627_776).toFixed(2)} TB`;
  if (safe >= 1_073_741_824) return `${(safe / 1_073_741_824).toFixed(2)} GB`;
  if (safe >= 1_048_576) return `${(safe / 1_048_576).toFixed(1)} MB`;
  if (safe >= 1_024) return `${(safe / 1_024).toFixed(0)} KB`;
  return `${Math.round(safe)} B`;
}

export function formatUptime(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) return `${d} 天 ${h} 小时 ${m} 分`;
  if (h > 0) return `${h} 小时 ${m} 分`;
  return `${m} 分钟`;
}
