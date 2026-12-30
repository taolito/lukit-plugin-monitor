import type { SpeedUnit } from "./types";

/** 统一前后端网速格式：基础单位整数，>=100 取 0 位小数，>=10 取 1 位，<10 取 2 位 */
export function formatSpeed(bps: number, unit: SpeedUnit = "bytes"): string {
  const safe = Math.max(0, Number.isFinite(bps) ? bps : 0);
  let val: number;
  let suffix: string;
  let isBase = false;

  if (unit === "bits") {
    const bits = safe * 8;
    if (bits >= 1_000_000_000) {
      val = bits / 1_000_000_000;
      suffix = "Gb/s";
    } else if (bits >= 1_000_000) {
      val = bits / 1_000_000;
      suffix = "Mb/s";
    } else if (bits >= 1_000) {
      val = bits / 1_000;
      suffix = "Kb/s";
    } else {
      val = bits;
      suffix = "b/s";
      isBase = true;
    }
  } else if (safe >= 1_073_741_824) {
    val = safe / 1_073_741_824;
    suffix = "GB/s";
  } else if (safe >= 1_048_576) {
    val = safe / 1_048_576;
    suffix = "MB/s";
  } else if (safe >= 1_024) {
    val = safe / 1_024;
    suffix = "KB/s";
  } else {
    val = safe;
    suffix = "B/s";
    isBase = true;
  }

  if (isBase || val >= 100) return `${val.toFixed(0)} ${suffix}`;
  if (val >= 10) return `${val.toFixed(1)} ${suffix}`;
  return `${val.toFixed(2)} ${suffix}`;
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
