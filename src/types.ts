export interface NetInterfaceSnapshot {
  name: string;
  rxBps: number;
  txBps: number;
  totalRx: number;
  totalTx: number;
}

export interface ProcessMetric {
  pid: number;
  name: string;
  cpuPercent: number;
  memoryBytes: number;
  diskReadBps: number;
  diskWriteBps: number;
}

export interface HistoryPoint {
  tsMs: number;
  cpu: number;
  mem: number;
  rxBps: number;
  txBps: number;
}

export interface MetricsSnapshot {
  timestampMs: number;
  cpuUsage: number;
  cpuCores: number[];
  cpuBrand: string;
  memUsedBytes: number;
  memTotalBytes: number;
  memUsage: number;
  netRxBps: number;
  netTxBps: number;
  activeInterface: string;
  interfaces: NetInterfaceSnapshot[];
  diskReadBps: number;
  diskWriteBps: number;
  diskUsedBytes: number;
  diskTotalBytes: number;
  cpuTempC: number | null;
  gpuUsage?: number | null;
  topProcesses: ProcessMetric[];
  history: HistoryPoint[];
  uptimeSecs: number;
}

export type TickMetricsPayload = Omit<MetricsSnapshot, "cpuBrand" | "history"> & {
  latestPoint?: HistoryPoint;
};

export type SubscriptionProfile = "full" | "lite";

export type FloatingLayout = "compact" | "detailed" | "horizontal";
export type SpeedUnit = "bytes" | "bits";
export type TaskbarMonitorPref = "primary" | "secondary";
export type TaskbarLayout = "standard" | "net_only" | "horizontal";
export type TaskbarPosition = "left" | "right" | "custom";
export type TaskbarBgMode = "transparent" | "auto" | "custom";
export type DisplayMetricKey =
  | "net_up"
  | "net_down"
  | "cpu"
  | "mem"
  | "gpu"
  | "disk_usage"
  | "disk_io"
  | "cpu_temp";

export interface MonitorConfig {
  showFloating: boolean;
  showTaskbar: boolean;
  lockPosition: boolean;
  clickThrough: boolean;
  hideOnFullscreen: boolean;
  alwaysOnTop: boolean;
  edgeDockBall: boolean;
  opacity: number;
  floatingX: number | null;
  floatingY: number | null;
  floatingLayout: FloatingLayout;
  taskbarLayout: TaskbarLayout;
  taskbarMonitor: TaskbarMonitorPref;
  taskbarPosition: TaskbarPosition;
  taskbarOffsetX: number;
  taskbarX: number | null;
  taskbarY: number | null;
  taskbarBgMode: TaskbarBgMode;
  taskbarBgColor: string;
  taskbarBgOpacity: number;
  refreshMs: number;
  speedUnit: SpeedUnit;
  netInterface: string;
  displaySlots: DisplayMetricKey[];
  metricLabels: Record<string, string>;
  alertEnabled: boolean;
  cpuAlertThreshold: number;
  memAlertThreshold: number;
  tempAlertThreshold: number;
  showTrayIcon: boolean;
}

export interface DailyTrafficEntry {
  date: string;
  rxBytes: number;
  txBytes: number;
}

export interface TrafficSummary {
  todayDate: string;
  todayRx: number;
  todayTx: number;
  monthRx: number;
  monthTx: number;
}

export interface TrafficHistory extends TrafficSummary {
  daily: DailyTrafficEntry[];
}

export interface PrivilegeStatus {
  elevated: boolean;
  platform: string;
  canReadHardwareSensors: boolean;
}

export interface AutostartStatus {
  declared: boolean;
  allowed: boolean;
  enabled: boolean;
  mode: string | null;
  pageId: string | null;
  delayMs: number;
}

export const DEFAULT_CONFIG: MonitorConfig = {
  showFloating: true,
  showTaskbar: true,
  lockPosition: false,
  clickThrough: false,
  hideOnFullscreen: true,
  alwaysOnTop: true,
  edgeDockBall: true,
  opacity: 0.94,
  floatingX: null,
  floatingY: null,
  floatingLayout: "compact",
  taskbarLayout: "standard",
  taskbarMonitor: "primary",
  taskbarPosition: "left",
  taskbarOffsetX: 0,
  taskbarX: null,
  taskbarY: null,
  taskbarBgMode: "transparent",
  taskbarBgColor: "#14161A",
  taskbarBgOpacity: 0,
  refreshMs: 1000,
  speedUnit: "bytes",
  netInterface: "auto",
  displaySlots: ["net_up", "net_down", "cpu", "mem"],
  metricLabels: {},
  alertEnabled: true,
  cpuAlertThreshold: 90,
  memAlertThreshold: 90,
  tempAlertThreshold: 85,
  showTrayIcon: false,
};
