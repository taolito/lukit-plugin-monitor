import { createLukitClient } from "@taolito/lukit-plugin-sdk";
import type {
  AutostartStatus,
  MetricsSnapshot,
  MonitorConfig,
  PrivilegeStatus,
  TrafficHistory,
} from "./types";
import { DEFAULT_CONFIG } from "./types";

export const lukit = createLukitClient();

export function isLukitRuntime(): boolean {
  if (typeof window === "undefined") return false;
  const w = window as unknown as Record<string, unknown>;
  if (typeof w.__lukitNativeInvoke === "function") return true;
  try {
    return window.parent !== window;
  } catch {
    return true;
  }
}

export function normalizeConfig(raw?: Partial<MonitorConfig> | null): MonitorConfig {
  if (!raw || typeof raw !== "object") return DEFAULT_CONFIG;
  const merged = { ...DEFAULT_CONFIG, ...raw };
  const slots =
    Array.isArray(merged.displaySlots) && merged.displaySlots.length === 4
      ? merged.displaySlots
      : DEFAULT_CONFIG.displaySlots;
  const labels =
    merged.metricLabels && typeof merged.metricLabels === "object"
      ? merged.metricLabels
      : {};
  return { ...merged, displaySlots: slots, metricLabels: labels };
}

const CONFIG_KEYS = Object.keys(DEFAULT_CONFIG) as (keyof MonitorConfig)[];

export function configsEqual(a: MonitorConfig, b: MonitorConfig): boolean {
  if (a === b) return true;
  for (let idx = 0; idx < CONFIG_KEYS.length; idx++) {
    const k = CONFIG_KEYS[idx];
    if (k === "displaySlots") {
      if (a.displaySlots.length !== b.displaySlots.length) return false;
      for (let i = 0; i < a.displaySlots.length; i++) {
        if (a.displaySlots[i] !== b.displaySlots[i]) return false;
      }
    } else if (k === "metricLabels") {
      const ak = Object.keys(a.metricLabels);
      const bk = Object.keys(b.metricLabels);
      if (ak.length !== bk.length) return false;
      for (const mk of ak) {
        if (
          !Object.prototype.hasOwnProperty.call(b.metricLabels, mk) ||
          a.metricLabels[mk] !== b.metricLabels[mk]
        ) {
          return false;
        }
      }
    } else if (a[k] !== b[k]) {
      return false;
    }
  }
  return true;
}

/** 仅提取适合跨设备同步的偏好字段，排除本机屏幕坐标 */
export function extractSyncableConfig(config: MonitorConfig): Partial<MonitorConfig> {
  const {
    floatingX: _fx,
    floatingY: _fy,
    taskbarX: _tx,
    taskbarY: _ty,
    ...syncable
  } = config;
  return syncable;
}

export function createDemoSnapshot(): MetricsSnapshot {
  const now = Date.now();
  const history = Array.from({ length: 48 }, (_, i) => {
    const wave = Math.sin(i * 0.28) * 10 + Math.cos(i * 0.13) * 6;
    const cpu = Math.max(8, Math.min(82, 26 + wave + (i % 7 === 0 ? 11 : 0)));
    const mem = Math.max(48, Math.min(72, 58 + Math.sin(i * 0.08) * 3.5));
    const rxBps = Math.max(
      180_000,
      Math.round((4.2 + Math.sin(i * 0.35) * 2.8 + (i > 34 ? 4.6 : 0)) * 1_048_576)
    );
    const txBps = Math.max(
      64_000,
      Math.round((0.65 + Math.cos(i * 0.25) * 0.42) * 1_048_576)
    );
    return {
      tsMs: now - (47 - i) * 1000,
      cpu,
      mem,
      rxBps,
      txBps,
    };
  });

  const last = history[history.length - 1];
  return {
    timestampMs: now,
    cpuUsage: last.cpu,
    cpuCores: [34, 22, 41, 18, 29, 25, 19, 31, 14, 27, 21, 16, 38, 24, 15, 20],
    cpuBrand: "AMD Ryzen 7 7840HS w/ Radeon 780M Graphics",
    memUsedBytes: 19_840_000_000,
    memTotalBytes: 34_359_738_368,
    memUsage: 57.7,
    netRxBps: last.rxBps,
    netTxBps: last.txBps,
    activeInterface: "all",
    interfaces: [
      {
        name: "WLAN (Wi-Fi 6E)",
        rxBps: last.rxBps - 120_000,
        txBps: last.txBps - 45_000,
        totalRx: 14_820_000_000,
        totalTx: 2_310_000_000,
      },
      {
        name: "Ethernet 2.5GbE",
        rxBps: 120_000,
        txBps: 45_000,
        totalRx: 3_120_000_000,
        totalTx: 640_000_000,
      },
    ],
    diskReadBps: 18_400_000,
    diskWriteBps: 6_250_000,
    diskUsedBytes: 512_000_000_000,
    diskTotalBytes: 1_000_000_000_000,
    cpuTempC: 54.5,
    gpuUsage: 31.4,
    topProcesses: [
      { pid: 14820, name: "Code.exe", cpuPercent: 8.4, memoryBytes: 1_420_000_000, diskReadBps: 2_400_000, diskWriteBps: 840_000 },
      { pid: 9312, name: "msedge.exe", cpuPercent: 6.2, memoryBytes: 2_180_000_000, diskReadBps: 1_100_000, diskWriteBps: 520_000 },
      { pid: 22104, name: "rust-analyzer.exe", cpuPercent: 5.1, memoryBytes: 1_890_000_000, diskReadBps: 6_800_000, diskWriteBps: 1_900_000 },
      { pid: 4108, name: "Lukit.exe", cpuPercent: 1.3, memoryBytes: 98_000_000, diskReadBps: 120_000, diskWriteBps: 64_000 },
      { pid: 18442, name: "lukit-monitor-win-x64.exe", cpuPercent: 0.4, memoryBytes: 6_400_000, diskReadBps: 0, diskWriteBps: 4_096 },
      { pid: 6204, name: "WeChat.exe", cpuPercent: 1.1, memoryBytes: 640_000_000, diskReadBps: 310_000, diskWriteBps: 180_000 },
      { pid: 8820, name: "Docker Desktop.exe", cpuPercent: 2.3, memoryBytes: 1_120_000_000, diskReadBps: 4_200_000, diskWriteBps: 2_100_000 },
    ],
    history,
    uptimeSecs: 184_320,
  };
}

export function createDemoTraffic(): TrafficHistory {
  const daily = [
    { date: "2026-12-12", rxBytes: 6_400_000_000, txBytes: 1_100_000_000 },
    { date: "2026-12-13", rxBytes: 9_200_000_000, txBytes: 1_800_000_000 },
    { date: "2026-12-14", rxBytes: 4_800_000_000, txBytes: 920_000_000 },
    { date: "2026-12-15", rxBytes: 11_600_000_000, txBytes: 2_400_000_000 },
    { date: "2026-12-16", rxBytes: 7_300_000_000, txBytes: 1_350_000_000 },
    { date: "2026-12-17", rxBytes: 8_900_000_000, txBytes: 1_620_000_000 },
    { date: "2026-12-18", rxBytes: 5_400_000_000, txBytes: 880_000_000 },
    { date: "2026-12-19", rxBytes: 14_100_000_000, txBytes: 3_100_000_000 },
    { date: "2026-12-20", rxBytes: 10_200_000_000, txBytes: 1_940_000_000 },
    { date: "2026-12-21", rxBytes: 6_900_000_000, txBytes: 1_240_000_000 },
    { date: "2026-12-22", rxBytes: 12_800_000_000, txBytes: 2_600_000_000 },
    { date: "2026-12-23", rxBytes: 9_500_000_000, txBytes: 1_780_000_000 },
    { date: "2026-12-24", rxBytes: 8_100_000_000, txBytes: 1_510_000_000 },
    { date: "2026-12-25", rxBytes: 5_840_000_000, txBytes: 1_090_000_000 },
  ];
  const monthRx = daily.reduce((s, d) => s + d.rxBytes, 0);
  const monthTx = daily.reduce((s, d) => s + d.txBytes, 0);
  return {
    todayDate: "2026-12-25",
    todayRx: 5_840_000_000,
    todayTx: 1_090_000_000,
    monthRx,
    monthTx,
    daily,
  };
}

export async function ensureMonitorSidecar(): Promise<string | null> {
  if (!isLukitRuntime()) return "demo-session";
  try {
    const info = await lukit.sidecar.ensure({
      restartPolicy: "on-failure",
      events: [
        "theme-changed",
        "power-event",
        "display-changed",
        "fullscreen-changed",
        "tray-menu-click",
      ],
    });
    return info.sessionId;
  } catch {
    return null;
  }
}

export async function sendSidecarCommand(
  sessionId: string | null,
  payload: Record<string, unknown>
): Promise<void> {
  if (!sessionId || !isLukitRuntime()) return;
  try {
    await lukit.sidecar.send(sessionId, payload);
  } catch {
    // ignore transient send errors during restart
  }
}

export async function fetchPrivilegeStatus(): Promise<PrivilegeStatus> {
  if (!isLukitRuntime()) {
    return { elevated: true, platform: "windows", canReadHardwareSensors: true };
  }
  try {
    return await lukit.system.getPrivilegeStatus();
  } catch {
    return { elevated: false, platform: "windows", canReadHardwareSensors: false };
  }
}

export async function fetchAutostartStatus(): Promise<AutostartStatus> {
  if (!isLukitRuntime()) {
    return {
      declared: true,
      allowed: true,
      enabled: true,
      mode: "sidecar",
      pageId: null,
      delayMs: 1500,
    };
  }
  try {
    return await lukit.autostart.getStatus();
  } catch {
    return {
      declared: true,
      allowed: true,
      enabled: false,
      mode: "sidecar",
      pageId: null,
      delayMs: 1500,
    };
  }
}

export async function loadInitialConfig(): Promise<MonitorConfig> {
  if (!isLukitRuntime()) return DEFAULT_CONFIG;
  try {
    const saved = (await lukit.sync.read()) as Partial<MonitorConfig> | null;
    if (saved && typeof saved === "object" && Object.keys(saved).length > 0) {
      return normalizeConfig(saved);
    }
  } catch {
    // ignore
  }
  return DEFAULT_CONFIG;
}

export async function persistSyncedConfig(config: MonitorConfig): Promise<void> {
  if (!isLukitRuntime()) return;
  try {
    await lukit.sync.write(extractSyncableConfig(config) as Record<string, unknown>);
  } catch {
    // ignore
  }
}
