import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Bell,
  Gauge,
  Layers,
  LayoutGrid,
  Lock,
  Monitor,
  MousePointerClick,
  Power,
  RotateCcw,
  ShieldCheck,
  Sliders,
  TvMinimal,
  Wifi,
} from "lucide-react";
import "./styles.css";
import type {
  AutostartStatus,
  DisplayMetricKey,
  FloatingLayout,
  MetricsSnapshot,
  MonitorConfig,
  PrivilegeStatus,
  SpeedUnit,
  TaskbarBgMode,
  TaskbarLayout,
  TaskbarPosition,
} from "./types";
import { DEFAULT_CONFIG } from "./types";
import { formatSpeed } from "./format";
import {
  createDemoSnapshot,
  ensureMonitorSidecar,
  fetchAutostartStatus,
  fetchPrivilegeStatus,
  isLukitRuntime,
  loadInitialConfig,
  lukit,
  persistSyncedConfig,
  sendSidecarCommand,
} from "./sdk";
import { WinToggleSwitch } from "./components/WinToggleSwitch";
import { FluentSelect } from "./components/FluentSelect";

type SectionId = "overlay" | "sampling" | "alerts" | "system";

const DISPLAY_METRIC_OPTIONS: { value: DisplayMetricKey; label: string; defaultPrefix: string }[] = [
  { value: "net_up", label: "上传网速", defaultPrefix: "↑" },
  { value: "net_down", label: "下载网速", defaultPrefix: "↓" },
  { value: "cpu", label: "CPU", defaultPrefix: "CPU" },
  { value: "mem", label: "内存", defaultPrefix: "MEM" },
  { value: "gpu", label: "GPU", defaultPrefix: "GPU" },
  { value: "disk_usage", label: "磁盘占用", defaultPrefix: "DSK" },
  { value: "disk_io", label: "磁盘读写", defaultPrefix: "IO" },
  { value: "cpu_temp", label: "CPU 温度", defaultPrefix: "TMP" },
];

const SLOT_LABELS = ["左上", "左下", "右上", "右下"];

function defaultPrefixFor(metric: DisplayMetricKey): string {
  return DISPLAY_METRIC_OPTIONS.find((o) => o.value === metric)?.defaultPrefix ?? metric.toUpperCase();
}

interface PreviewSlot {
  prefix: string;
  value: string;
  color?: string;
}

function resolvePreviewSlot(
  metric: DisplayMetricKey,
  snap: MetricsSnapshot,
  cfg: MonitorConfig
): PreviewSlot {
  const custom = (cfg.metricLabels ?? {})[metric]?.trim();
  const diskPct =
    snap.diskTotalBytes > 0 ? Math.round((snap.diskUsedBytes / snap.diskTotalBytes) * 100) : 0;
  switch (metric) {
    case "net_up":
      return {
        prefix: custom || "↑",
        value: formatSpeed(snap.netTxBps, cfg.speedUnit),
        color: "var(--accent)",
      };
    case "net_down":
      return {
        prefix: custom || "↓",
        value: formatSpeed(snap.netRxBps, cfg.speedUnit),
        color: "var(--green)",
      };
    case "cpu":
      return { prefix: custom || "CPU", value: `${Math.round(snap.cpuUsage)}%` };
    case "mem":
      return { prefix: custom || "MEM", value: `${Math.round(snap.memUsage)}%` };
    case "gpu":
      return {
        prefix: custom || "GPU",
        value: snap.gpuUsage != null ? `${Math.round(snap.gpuUsage)}%` : "--%",
      };
    case "disk_usage":
      return { prefix: custom || "DSK", value: `${diskPct}%` };
    case "disk_io":
      return {
        prefix: custom || "IO",
        value: formatSpeed(snap.diskReadBps + snap.diskWriteBps, cfg.speedUnit),
      };
    case "cpu_temp":
      return {
        prefix: custom || "TMP",
        value: snap.cpuTempC != null ? `${Math.round(snap.cpuTempC)}°C` : "--°C",
      };
  }
}

function parseInitialParams(): { section: SectionId; theme: "dark" | "light" } {
  const params = new URLSearchParams(window.location.search);
  const rawSec = params.get("section");
  const section: SectionId =
    rawSec === "sampling" || rawSec === "alerts" || rawSec === "system"
      ? rawSec
      : "overlay";
  const rawTheme = params.get("theme");
  const theme: "dark" | "light" = rawTheme === "light" ? "light" : "dark";
  return { section, theme };
}

export function SettingsApp() {
  const initial = useMemo(() => parseInitialParams(), []);
  const [section, setSection] = useState<SectionId>(initial.section);
  const [theme, setTheme] = useState<"dark" | "light">(initial.theme);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [config, setConfig] = useState<MonitorConfig>(DEFAULT_CONFIG);
  const configRef = useRef<MonitorConfig>(DEFAULT_CONFIG);
  useEffect(() => {
    configRef.current = config;
  }, [config]);
  const [privilege, setPrivilege] = useState<PrivilegeStatus>({
    elevated: false,
    platform: "windows",
    canReadHardwareSensors: false,
  });
  const [autostart, setAutostart] = useState<AutostartStatus>({
    declared: true,
    allowed: true,
    enabled: true,
    mode: "sidecar",
    pageId: null,
    delayMs: 1500,
  });
  const [savedNotice, setSavedNotice] = useState(false);
  const [interfaces, setInterfaces] = useState<string[]>([]);
  const [activeInterface, setActiveInterface] = useState<string>("auto");
  const [snapshot, setSnapshot] = useState<MetricsSnapshot>(() => createDemoSnapshot());

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  useEffect(() => {
    let disposed = false;

    const init = async () => {
      const [cfg, priv, auto] = await Promise.all([
        loadInitialConfig(),
        fetchPrivilegeStatus(),
        fetchAutostartStatus(),
      ]);
      if (disposed) return;
      setConfig(cfg);
      setPrivilege(priv);
      setAutostart(auto);

      const sid = await ensureMonitorSidecar();
      if (disposed) return;
      setSessionId(sid);
      if (sid) {
        await sendSidecarCommand(sid, { cmd: "get_state" });
      }
    };
    void init();

    if (!isLukitRuntime()) {
      return () => {
        disposed = true;
      };
    }

    const unsubTheme = lukit.onThemeChange((info) => {
      const nextMode = info?.resolvedTheme ?? info?.theme;
      if (nextMode === "light" || nextMode === "dark") {
        setTheme(nextMode);
      }
    });

    const unsubSidecar = lukit.onSidecarEvent((ev) => {
      if (ev.event !== "stdout") return;
      try {
        const parsed =
          ev.json && typeof ev.json === "object"
            ? ev.json
            : ev.data
            ? JSON.parse(ev.data)
            : null;
        if (!parsed || typeof parsed !== "object") return;
        const msg = parsed as Record<string, unknown>;
        if (msg.type === "monitor:snapshot") {
          if (msg.config) {
            const liveCfg = { ...DEFAULT_CONFIG, ...(msg.config as Partial<MonitorConfig>) };
            configRef.current = liveCfg;
            setConfig(liveCfg);
          }
          if (msg.snapshot) {
            const snap = msg.snapshot as MetricsSnapshot;
            setSnapshot(snap);
            if (Array.isArray(snap.interfaces)) {
              setInterfaces(snap.interfaces.map((i) => i.name));
            }
            if (snap.activeInterface) {
              setActiveInterface(snap.activeInterface);
            }
          }
        } else if (msg.type === "monitor:config" && msg.config) {
          const liveCfg = { ...DEFAULT_CONFIG, ...(msg.config as Partial<MonitorConfig>) };
          configRef.current = liveCfg;
          setConfig(liveCfg);
        }
      } catch {
        // ignore
      }
    });

    return () => {
      disposed = true;
      unsubTheme();
      unsubSidecar();
    };
  }, []);

  const updateConfig = useCallback(
    (patch: Partial<MonitorConfig>) => {
      const next = { ...configRef.current, ...patch };
      configRef.current = next;
      setConfig(next);
      void sendSidecarCommand(sessionId, { cmd: "set_config", config: next });
      void persistSyncedConfig(next);
      setSavedNotice(true);
      window.setTimeout(() => setSavedNotice(false), 1400);
    },
    [sessionId]
  );

  const handleOpenAutostartSettings = useCallback(async () => {
    if (!isLukitRuntime()) return;
    try {
      await lukit.autostart.openSettings();
    } catch {
      // ignore
    }
  }, []);

  const taskbarPreviewStyle = useMemo<React.CSSProperties>(() => {
    if (config.taskbarBgMode === "transparent") {
      return { background: "transparent", borderColor: "transparent" };
    }
    if (config.taskbarBgMode === "custom") {
      const hex = config.taskbarBgColor.replace("#", "");
      const r = parseInt(hex.slice(0, 2), 16) || 20;
      const g = parseInt(hex.slice(2, 4), 16) || 22;
      const b = parseInt(hex.slice(4, 6), 16) || 26;
      const a = Math.max(0, Math.min(1, config.taskbarBgOpacity));
      return {
        background: `rgba(${r}, ${g}, ${b}, ${a})`,
        borderColor: a === 0 ? "transparent" : "rgba(255, 255, 255, 0.12)",
      };
    }
    return {};
  }, [config.taskbarBgMode, config.taskbarBgColor, config.taskbarBgOpacity]);

  const activeSlots: DisplayMetricKey[] =
    Array.isArray(config.displaySlots) && config.displaySlots.length === 4
      ? config.displaySlots
      : ["net_up", "net_down", "cpu", "mem"];
  const previewSlots = activeSlots.map((m) => resolvePreviewSlot(m, snapshot, config));

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="nav-section-label">偏好设置</div>
        <button
          type="button"
          className={`nav-item ${section === "overlay" ? "active" : ""}`}
          onClick={() => setSection("overlay")}
        >
          <Layers size={15} />
          <span>外观</span>
        </button>
        <button
          type="button"
          className={`nav-item ${section === "sampling" ? "active" : ""}`}
          onClick={() => setSection("sampling")}
        >
          <Gauge size={15} />
          <span>采集</span>
        </button>
        <button
          type="button"
          className={`nav-item ${section === "alerts" ? "active" : ""}`}
          onClick={() => setSection("alerts")}
        >
          <Bell size={15} />
          <span>告警</span>
        </button>
        <button
          type="button"
          className={`nav-item ${section === "system" ? "active" : ""}`}
          onClick={() => setSection("system")}
        >
          <Power size={15} />
          <span>系统</span>
        </button>

        <div className="sidebar-footer">
          <div className="sidecar-pill">
            <span className="dot-live" />
            <span>{savedNotice ? "已保存" : "实时生效"}</span>
          </div>
        </div>
      </aside>

      <main className="content-pane">
        {section === "overlay" && (
          <>
            <div className="page-header">
              <div className="page-title">外观</div>
            </div>

            <div className="preview-stage">
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 16, flexWrap: "wrap" }}>
                <div>
                  <div style={{ fontSize: 11, color: "var(--text-tertiary)", marginBottom: 6 }}>
                    悬浮窗 · {Math.round(config.opacity * 100)}%
                  </div>
                  <div className="native-capsule mono" style={{ opacity: config.opacity }}>
                    {config.floatingLayout === "horizontal" ? (
                      <div style={{ display: "flex", gap: 14, fontSize: 12, alignItems: "center" }}>
                        {previewSlots.map((slot, i) => (
                          <span key={i} style={{ color: slot.color }}>
                            {slot.prefix} {slot.value}
                          </span>
                        ))}
                      </div>
                    ) : config.floatingLayout === "detailed" ? (
                      <div style={{ display: "grid", gridTemplateColumns: "auto 104px", columnGap: 12, rowGap: 4, fontSize: 12 }}>
                        {previewSlots.map((slot, i) => (
                          <React.Fragment key={i}>
                            <span style={{ color: slot.color || "var(--text-secondary)" }}>
                              {slot.prefix}
                            </span>
                            <span style={{ textAlign: "right", color: slot.color }}>
                              {slot.value}
                            </span>
                          </React.Fragment>
                        ))}
                      </div>
                    ) : (
                      <div style={{ display: "grid", gridTemplateColumns: "auto auto", columnGap: 16, rowGap: 4, fontSize: 12 }}>
                        <span style={{ color: previewSlots[0].color }}>
                          {previewSlots[0].prefix} {previewSlots[0].value}
                        </span>
                        <span style={{ color: previewSlots[2].color }}>
                          {previewSlots[2].prefix} {previewSlots[2].value}
                        </span>
                        <span style={{ color: previewSlots[1].color }}>
                          {previewSlots[1].prefix} {previewSlots[1].value}
                        </span>
                        <span style={{ color: previewSlots[3].color }}>
                          {previewSlots[3].prefix} {previewSlots[3].value}
                        </span>
                      </div>
                    )}
                  </div>
                </div>

                <div style={{ flex: 1, minWidth: 260 }}>
                  <div style={{ fontSize: 11, color: "var(--text-tertiary)", marginBottom: 6 }}>
                    任务栏 · {config.taskbarMonitor === "secondary" ? "副屏" : "主屏"}
                  </div>
                  <div
                    className="native-taskbar-mock"
                    style={{
                      justifyContent:
                        config.taskbarPosition === "left" ? "space-between" : "flex-end",
                    }}
                  >
                    <div
                      className="taskbar-strip-mock"
                      style={{
                        ...taskbarPreviewStyle,
                        gridTemplateColumns:
                          config.taskbarLayout === "net_only"
                            ? "auto"
                            : config.taskbarLayout === "horizontal"
                            ? "repeat(4, auto)"
                            : undefined,
                      }}
                    >
                      {config.taskbarLayout === "net_only" ? (
                        <>
                          <span style={{ color: previewSlots[0].color }}>
                            {previewSlots[0].prefix} {previewSlots[0].value}
                          </span>
                          <span style={{ color: previewSlots[1].color }}>
                            {previewSlots[1].prefix} {previewSlots[1].value}
                          </span>
                        </>
                      ) : config.taskbarLayout === "horizontal" ? (
                        previewSlots.map((slot, i) => (
                          <span key={i} style={{ color: slot.color }}>
                            {slot.prefix} {slot.value}
                          </span>
                        ))
                      ) : (
                        <>
                          <span style={{ color: previewSlots[0].color }}>
                            {previewSlots[0].prefix} {previewSlots[0].value}
                          </span>
                          <span style={{ color: previewSlots[2].color }}>
                            {previewSlots[2].prefix} {previewSlots[2].value}
                          </span>
                          <span style={{ color: previewSlots[1].color }}>
                            {previewSlots[1].prefix} {previewSlots[1].value}
                          </span>
                          <span style={{ color: previewSlots[3].color }}>
                            {previewSlots[3].prefix} {previewSlots[3].value}
                          </span>
                        </>
                      )}
                    </div>
                    <span className="mono" style={{ fontSize: 11, opacity: 0.72 }}>
                      14:25
                    </span>
                  </div>
                </div>
              </div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Monitor size={16} className="settings-icon" />
                  <div className="settings-label">桌面悬浮窗</div>
                </div>
                <WinToggleSwitch
                  checked={config.showFloating}
                  onChange={(v) => updateConfig({ showFloating: v })}
                />
              </div>

              {config.showFloating && (
                <>
                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Monitor size={16} className="settings-icon" />
                      <div>
                        <div className="settings-label">靠边缩为圆球</div>
                        <div className="settings-desc">拖至左右边缘收缩，拖离恢复</div>
                      </div>
                    </div>
                    <WinToggleSwitch
                      checked={config.edgeDockBall}
                      onChange={(v) => updateConfig({ edgeDockBall: v })}
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Sliders size={16} className="settings-icon" />
                      <div className="settings-label">悬浮窗布局</div>
                    </div>
                    <FluentSelect
                      value={config.floatingLayout}
                      options={[
                        { value: "compact", label: "紧凑 2×2" },
                        { value: "detailed", label: "详细 4 行" },
                        { value: "horizontal", label: "横向单行" },
                      ]}
                      onChange={(v) => updateConfig({ floatingLayout: v as FloatingLayout })}
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Layers size={16} className="settings-icon" />
                      <div>
                        <div className="settings-label">不透明度</div>
                        <div className="settings-desc">{Math.round(config.opacity * 100)}%</div>
                      </div>
                    </div>
                    <input
                      type="range"
                      className="range-input"
                      min={40}
                      max={100}
                      value={Math.round(config.opacity * 100)}
                      onChange={(e) =>
                        updateConfig({ opacity: Number(e.target.value) / 100 })
                      }
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <MousePointerClick size={16} className="settings-icon" />
                      <div>
                        <div className="settings-label">鼠标穿透</div>
                        <div className="settings-desc">按住 Ctrl 可临时操作</div>
                      </div>
                    </div>
                    <WinToggleSwitch
                      checked={config.clickThrough}
                      onChange={(v) => updateConfig({ clickThrough: v })}
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Lock size={16} className="settings-icon" />
                      <div className="settings-label">锁定位置</div>
                    </div>
                    <WinToggleSwitch
                      checked={config.lockPosition}
                      onChange={(v) => updateConfig({ lockPosition: v })}
                    />
                  </div>
                </>
              )}

              <div className="settings-card">
                <div className="settings-card-left">
                  <TvMinimal size={16} className="settings-icon" />
                  <div className="settings-label">任务栏监视条</div>
                </div>
                <WinToggleSwitch
                  checked={config.showTaskbar}
                  onChange={(v) => updateConfig({ showTaskbar: v })}
                />
              </div>

              {config.showTaskbar && (
                <>
                  <div className="settings-card">
                    <div className="settings-card-left">
                      <LayoutGrid size={16} className="settings-icon" />
                      <div className="settings-label">任务栏样式</div>
                    </div>
                    <FluentSelect
                      value={config.taskbarLayout}
                      options={[
                        { value: "standard", label: "双行标准" },
                        { value: "net_only", label: "仅网速" },
                        { value: "horizontal", label: "单行横向" },
                      ]}
                      onChange={(v) => updateConfig({ taskbarLayout: v as TaskbarLayout })}
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Sliders size={16} className="settings-icon" />
                      <div className="settings-label">任务栏位置</div>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <FluentSelect
                        value={config.taskbarPosition}
                        options={[
                          { value: "left", label: "最左侧" },
                          { value: "right", label: "托盘左侧" },
                          { value: "custom", label: "自由拖拽" },
                        ]}
                        onChange={(v) => updateConfig({ taskbarPosition: v as TaskbarPosition })}
                      />
                      {config.taskbarPosition !== "custom" && (
                        <input
                          type="number"
                          className="num-input"
                          min={-400}
                          max={1200}
                          step={4}
                          value={config.taskbarOffsetX}
                          onChange={(e) =>
                            updateConfig({ taskbarOffsetX: Number(e.target.value) || 0 })
                          }
                        />
                      )}
                    </div>
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Monitor size={16} className="settings-icon" />
                      <div className="settings-label">所在显示器</div>
                    </div>
                    <FluentSelect
                      value={config.taskbarMonitor}
                      options={[
                        { value: "primary", label: "主屏" },
                        { value: "secondary", label: "副屏" },
                      ]}
                      onChange={(v) =>
                        updateConfig({
                          taskbarMonitor: v === "secondary" ? "secondary" : "primary",
                        })
                      }
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Layers size={16} className="settings-icon" />
                      <div className="settings-label">任务栏背景</div>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <FluentSelect
                        value={config.taskbarBgMode}
                        options={[
                          { value: "transparent", label: "透明" },
                          { value: "auto", label: "跟随主题" },
                          { value: "custom", label: "自定义" },
                        ]}
                        onChange={(v) =>
                          updateConfig({
                            taskbarBgMode: v as TaskbarBgMode,
                            taskbarBgOpacity:
                              v === "transparent"
                                ? 0
                                : config.taskbarBgOpacity <= 0.01
                                ? 0.82
                                : config.taskbarBgOpacity,
                          })
                        }
                      />
                      {config.taskbarBgMode === "custom" && (
                        <>
                          <input
                            type="color"
                            className="color-input"
                            value={config.taskbarBgColor}
                            onChange={(e) => updateConfig({ taskbarBgColor: e.target.value })}
                          />
                          <input
                            type="range"
                            className="range-input"
                            min={0}
                            max={100}
                            value={Math.round(config.taskbarBgOpacity * 100)}
                            onChange={(e) =>
                              updateConfig({ taskbarBgOpacity: Number(e.target.value) / 100 })
                            }
                          />
                        </>
                      )}
                    </div>
                  </div>
                </>
              )}

              <div className="settings-card-col">
                <div className="card-row-between">
                  <div className="settings-card-left">
                    <LayoutGrid size={16} className="settings-icon" />
                    <div>
                      <div className="settings-label">显示项与前缀</div>
                      <div className="settings-desc">留空使用默认前缀</div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn"
                    onClick={() =>
                      updateConfig({
                        displaySlots: ["net_up", "net_down", "cpu", "mem"],
                        metricLabels: {},
                      })
                    }
                  >
                    <RotateCcw size={13} />
                    <span>重置</span>
                  </button>
                </div>

                <div className="slot-editor-grid">
                  {[0, 1, 2, 3].map((idx) => {
                    const currentSlots: DisplayMetricKey[] =
                      Array.isArray(config.displaySlots) && config.displaySlots.length === 4
                        ? config.displaySlots
                        : ["net_up", "net_down", "cpu", "mem"];
                    const metric = currentSlots[idx];
                    const customLabel = (config.metricLabels ?? {})[metric] ?? "";
                    return (
                      <div key={idx} className="slot-editor-item">
                        <div className="slot-editor-pos">{SLOT_LABELS[idx]}</div>
                        <div className="slot-editor-controls">
                          <FluentSelect
                            value={metric}
                            options={DISPLAY_METRIC_OPTIONS.map((o) => ({
                              value: o.value,
                              label: o.label,
                            }))}
                            onChange={(nextMetric) => {
                              const updated = [...currentSlots] as DisplayMetricKey[];
                              updated[idx] = nextMetric as DisplayMetricKey;
                              updateConfig({ displaySlots: updated });
                            }}
                          />
                          <input
                            type="text"
                            className="slot-prefix-input"
                            maxLength={8}
                            value={customLabel}
                            placeholder={defaultPrefixFor(metric)}
                            onChange={(e) => {
                              const val = e.target.value;
                              const nextLabels = { ...(config.metricLabels ?? {}) };
                              if (val.trim() === "") {
                                delete nextLabels[metric];
                              } else {
                                nextLabels[metric] = val;
                              }
                              updateConfig({ metricLabels: nextLabels });
                            }}
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          </>
        )}

        {section === "sampling" && (
          <>
            <div className="page-header">
              <div className="page-title">采集</div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Gauge size={16} className="settings-icon" />
                  <div className="settings-label">刷新频率</div>
                </div>
                <FluentSelect
                  value={String(config.refreshMs)}
                  options={[
                    { value: "500", label: "500 ms" },
                    { value: "1000", label: "1000 ms" },
                    { value: "2000", label: "2000 ms" },
                  ]}
                  onChange={(v) => updateConfig({ refreshMs: Number(v) })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Wifi size={16} className="settings-icon" />
                  <div className="settings-label">网速单位</div>
                </div>
                <FluentSelect
                  value={config.speedUnit}
                  options={[
                    { value: "bytes", label: "MB/s (字节)" },
                    { value: "bits", label: "Mb/s (比特)" },
                  ]}
                  onChange={(v) => updateConfig({ speedUnit: v as SpeedUnit })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Wifi size={16} className="settings-icon" />
                  <div className="settings-label">监听网卡</div>
                </div>
                <FluentSelect
                  value={config.netInterface}
                  options={[
                    {
                      value: "auto",
                      label:
                        config.netInterface === "auto" &&
                        activeInterface &&
                        activeInterface !== "all"
                          ? `自动 (${activeInterface})`
                          : "自动",
                    },
                    { value: "all", label: "全部汇总" },
                    ...interfaces.map((name) => ({ value: name, label: name })),
                  ]}
                  onChange={(v) => updateConfig({ netInterface: v })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Monitor size={16} className="settings-icon" />
                  <div className="settings-label">全屏自动隐藏</div>
                </div>
                <WinToggleSwitch
                  checked={config.hideOnFullscreen}
                  onChange={(v) => updateConfig({ hideOnFullscreen: v })}
                />
              </div>
            </div>
          </>
        )}

        {section === "alerts" && (
          <>
            <div className="page-header">
              <div className="page-title">告警</div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Bell size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">超阈值通知</div>
                    <div className="settings-desc">同类告警 60 秒冷却</div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.alertEnabled}
                  onChange={(v) => updateConfig({ alertEnabled: v })}
                />
              </div>

              {config.alertEnabled && (
                <>
                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Gauge size={16} className="settings-icon" />
                      <div className="settings-label">CPU 阈值 (%)</div>
                    </div>
                    <input
                      type="number"
                      className="num-input"
                      min={50}
                      max={100}
                      value={config.cpuAlertThreshold}
                      onChange={(e) =>
                        updateConfig({ cpuAlertThreshold: Number(e.target.value) || 90 })
                      }
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Gauge size={16} className="settings-icon" />
                      <div className="settings-label">内存阈值 (%)</div>
                    </div>
                    <input
                      type="number"
                      className="num-input"
                      min={50}
                      max={100}
                      value={config.memAlertThreshold}
                      onChange={(e) =>
                        updateConfig({ memAlertThreshold: Number(e.target.value) || 90 })
                      }
                    />
                  </div>

                  <div className="settings-card">
                    <div className="settings-card-left">
                      <Gauge size={16} className="settings-icon" />
                      <div className="settings-label">温度阈值 (°C)</div>
                    </div>
                    <input
                      type="number"
                      className="num-input"
                      min={55}
                      max={105}
                      value={config.tempAlertThreshold}
                      onChange={(e) =>
                        updateConfig({ tempAlertThreshold: Number(e.target.value) || 85 })
                      }
                    />
                  </div>
                </>
              )}
            </div>
          </>
        )}

        {section === "system" && (
          <>
            <div className="page-header">
              <div className="page-title">系统</div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Power size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">开机自启动</div>
                    <div className="settings-desc">
                      {autostart.enabled ? "已开启" : "未开启"}
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn primary"
                  onClick={handleOpenAutostartSettings}
                >
                  管理
                </button>
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <ShieldCheck size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">管理员权限</div>
                    <div className="settings-desc">
                      {privilege.elevated ? "支持完整传感器" : "部分温度传感器受限"}
                    </div>
                  </div>
                </div>
                <span className={`badge ${privilege.elevated ? "ok" : "warn"}`}>
                  {privilege.elevated ? "已提权" : "标准"}
                </span>
              </div>
            </div>
          </>
        )}
      </main>
    </div>
  );
}
