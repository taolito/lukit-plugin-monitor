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
  { value: "net_up", label: "上传网速", defaultPrefix: "↑ 箭头" },
  { value: "net_down", label: "下载网速", defaultPrefix: "↓ 箭头" },
  { value: "cpu", label: "CPU 使用率", defaultPrefix: "CPU" },
  { value: "mem", label: "内存使用率", defaultPrefix: "MEM" },
  { value: "gpu", label: "GPU 使用率", defaultPrefix: "GPU" },
  { value: "disk_usage", label: "磁盘占用率", defaultPrefix: "DSK" },
  { value: "disk_io", label: "磁盘读写速率", defaultPrefix: "IO" },
  { value: "cpu_temp", label: "CPU 温度", defaultPrefix: "TMP" },
];

const SLOT_LABELS = ["左上（第 1 项）", "左下（第 2 项）", "右上（第 3 项）", "右下（第 4 项）"];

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
  const [activeInterface, setActiveInterface] = useState<string>('auto');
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
        <div className="nav-section-label">监控偏好设置</div>
        <button
          type="button"
          className={`nav-item ${section === "overlay" ? "active" : ""}`}
          onClick={() => setSection("overlay")}
        >
          <Layers size={15} />
          <span>悬浮与任务栏</span>
        </button>
        <button
          type="button"
          className={`nav-item ${section === "sampling" ? "active" : ""}`}
          onClick={() => setSection("sampling")}
        >
          <Gauge size={15} />
          <span>采集与单位</span>
        </button>
        <button
          type="button"
          className={`nav-item ${section === "alerts" ? "active" : ""}`}
          onClick={() => setSection("alerts")}
        >
          <Bell size={15} />
          <span>阈值告警</span>
        </button>
        <button
          type="button"
          className={`nav-item ${section === "system" ? "active" : ""}`}
          onClick={() => setSection("system")}
        >
          <Power size={15} />
          <span>权限与自启动</span>
        </button>

        <div className="sidebar-footer">
          <div className="sidecar-pill">
            <span className="dot-live" />
            <span>{savedNotice ? "已实时同步引擎" : "修改即时生效"}</span>
          </div>
        </div>
      </aside>

      <main className="content-pane">
        {section === "overlay" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">悬浮窗与任务栏外观</div>
                <div className="page-subtitle">
                  原生 Rust + tiny-skia 绘制参数，修改后无需重启插件
                </div>
              </div>
              <span className="badge accent">实时热更新</span>
            </div>

            {/* 实时预览台（同步反映自定义槽位、前缀、布局与透明底色） */}
            <div className="preview-stage">
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 16, flexWrap: "wrap" }}>
                <div>
                  <div style={{ fontSize: 11, color: "var(--text-tertiary)", marginBottom: 6 }}>
                    桌面悬浮窗预览（透明度 {Math.round(config.opacity * 100)}%）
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
                    Windows 任务栏贴合条预览（
                    {config.taskbarMonitor === "secondary" ? "副屏" : "主屏"} ·{" "}
                    {config.taskbarPosition === "left"
                      ? "任务栏最左侧"
                      : config.taskbarPosition === "custom"
                      ? "自由拖拽定位"
                      : "系统托盘左侧"}
                    ·{" "}
                    {config.taskbarBgMode === "transparent"
                      ? "透明背景"
                      : config.taskbarBgMode === "custom"
                      ? `自定义 ${Math.round(config.taskbarBgOpacity * 100)}%`
                      : "主题底色"}
                    ）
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
                  <div>
                    <div className="settings-label">桌面悬浮窗</div>
                    <div className="settings-desc">开启独立的原生无边框监控浮窗</div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.showFloating}
                  onChange={(v) => updateConfig({ showFloating: v })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <TvMinimal size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">任务栏贴合条</div>
                    <div className="settings-desc">支持最左侧、托盘左侧或自由拖拽定位显示网速与负载</div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.showTaskbar}
                  onChange={(v) => updateConfig({ showTaskbar: v })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <LayoutGrid size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">任务栏监视条样式</div>
                    <div className="settings-desc">悬停可查看详情弹卡，右键可直接切换样式与网卡</div>
                  </div>
                </div>
                <FluentSelect
                  value={config.taskbarLayout}
                  options={[
                    { value: "standard", label: "标准双行（网速 + CPU/MEM）" },
                    { value: "net_only", label: "极简双行（仅网速）" },
                    { value: "horizontal", label: "单行横向" },
                  ]}
                  onChange={(v) => updateConfig({ taskbarLayout: v as TaskbarLayout })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Sliders size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">任务栏显示位置与水平偏移</div>
                    <div className="settings-desc">自由拖拽模式下可直接拖动任务栏条定位</div>
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <FluentSelect
                    value={config.taskbarPosition}
                    options={[
                      { value: "left", label: "任务栏最左侧" },
                      { value: "right", label: "系统托盘左侧" },
                      { value: "custom", label: "自由拖拽定位" },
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
                  <div>
                    <div className="settings-label">任务栏所在显示器</div>
                    <div className="settings-desc">多屏环境下可选择贴合主屏任务栏或副屏任务栏</div>
                  </div>
                </div>
                <FluentSelect
                  value={config.taskbarMonitor}
                  options={[
                    { value: "primary", label: "主屏任务栏" },
                    { value: "secondary", label: "副屏任务栏" },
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
                  <div>
                    <div className="settings-label">任务栏背景样式</div>
                    <div className="settings-desc">支持完全透明、跟随主题底色或自定义背景色与透明度</div>
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <FluentSelect
                    value={config.taskbarBgMode}
                    options={[
                      { value: "transparent", label: "完全透明" },
                      { value: "auto", label: "跟随深浅色主题" },
                      { value: "custom", label: "自定义颜色" },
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

              <div className="settings-card">
                <div className="settings-card-left">
                  <Sliders size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">悬浮窗布局样式</div>
                    <div className="settings-desc">在紧凑 2×2、详细 4 行与横向单行之间切换</div>
                  </div>
                </div>
                <FluentSelect
                  value={config.floatingLayout}
                  options={[
                    { value: "compact", label: "紧凑 2×2 网格" },
                    { value: "detailed", label: "详细 4 行面板" },
                    { value: "horizontal", label: "横向单行胶囊" },
                  ]}
                  onChange={(v) => updateConfig({ floatingLayout: v as FloatingLayout })}
                />
              </div>

              <div className="settings-card-col">
                <div className="card-row-between">
                  <div className="settings-card-left">
                    <LayoutGrid size={16} className="settings-icon" />
                    <div>
                      <div className="settings-label">自定义展示项与前缀文字</div>
                      <div className="settings-desc">
                        自由替换为 GPU / 磁盘 / 温度等指标，并修改前缀（如 MEM → 内存）；插件自动对齐上下前缀与宽度
                      </div>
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
                    <span>恢复默认</span>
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
                            title="留空则使用默认前缀，支持中文或英文（最多 8 字）"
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

              <div className="settings-card">
                <div className="settings-card-left">
                  <Layers size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">悬浮窗不透明度</div>
                    <div className="settings-desc">当前 {Math.round(config.opacity * 100)}%（支持 40%–100%）</div>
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
                    <div className="settings-label">鼠标穿透模式</div>
                    <div className="settings-desc">默认忽略鼠标点击，按住 Ctrl 键临时恢复拖拽与右键菜单</div>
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
                  <div>
                    <div className="settings-label">锁定悬浮窗位置</div>
                    <div className="settings-desc">防止日常操作误拖移监控浮窗</div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.lockPosition}
                  onChange={(v) => updateConfig({ lockPosition: v })}
                />
              </div>
            </div>
          </>
        )}

        {section === "sampling" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">采集频率与单位格式</div>
                <div className="page-subtitle">
                  调整 Rust Sidecar 采样间隔、网速单位及监听网卡
                </div>
              </div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Gauge size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">采样刷新周期</div>
                    <div className="settings-desc">默认 1000 ms，降低频率可进一步减少 CPU 唤醒</div>
                  </div>
                </div>
                <FluentSelect
                  value={String(config.refreshMs)}
                  options={[
                    { value: "500", label: "500 ms（高灵敏）" },
                    { value: "1000", label: "1000 ms（推荐）" },
                    { value: "2000", label: "2000 ms（节能）" },
                  ]}
                  onChange={(v) => updateConfig({ refreshMs: Number(v) })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Wifi size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">网速显示单位</div>
                    <div className="settings-desc">按字节（KB/s、MB/s）或按比特（Kb/s、Mb/s）换算</div>
                  </div>
                </div>
                <FluentSelect
                  value={config.speedUnit}
                  options={[
                    { value: "bytes", label: "字节/秒 (MB/s)" },
                    { value: "bits", label: "比特/秒 (Mb/s)" },
                  ]}
                  onChange={(v) => updateConfig({ speedUnit: v as SpeedUnit })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Wifi size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">多网卡流量统计模式</div>
                    <div className="settings-desc">
                      「全部网卡汇总」累加所有非回环网卡；若开启 VPN/虚拟网卡出现双倍统计，建议切换「自动选最活跃网卡」或指定物理网卡
                    </div>
                  </div>
                </div>
                <FluentSelect
                  value={config.netInterface}
                  options={[
                    { value: "all", label: "全部网卡汇总" },
                    {
                      value: "auto",
                      label:
                        config.netInterface === "auto" &&
                        activeInterface &&
                        activeInterface !== "all"
                          ? `自动 (${activeInterface})`
                          : "自动选最活跃网卡",
                    },
                    ...interfaces.map((name) => ({ value: name, label: name })),
                  ]}
                  onChange={(v) => updateConfig({ netInterface: v })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Monitor size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">全屏应用自动隐藏</div>
                    <div className="settings-desc">响应 Lukit 全屏状态广播，游戏或演示时自动避让</div>
                  </div>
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
              <div>
                <div className="page-title">资源超阈值告警</div>
                <div className="page-subtitle">
                  超过设定阈值时通过 Lukit 宿主发送系统级通知（内置 60 秒冷却防打扰）
                </div>
              </div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Bell size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">启用超阈值系统通知</div>
                    <div className="settings-desc">CPU、内存或温度持续超标时发出提醒</div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.alertEnabled}
                  onChange={(v) => updateConfig({ alertEnabled: v })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Gauge size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">CPU 占用告警阈值 (%)</div>
                    <div className="settings-desc">推荐范围 80% – 95%</div>
                  </div>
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
                  <div>
                    <div className="settings-label">内存占用告警阈值 (%)</div>
                    <div className="settings-desc">推荐范围 85% – 95%</div>
                  </div>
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
                  <div>
                    <div className="settings-label">CPU 温度告警阈值 (°C)</div>
                    <div className="settings-desc">需硬件传感器可读（Windows 建议以管理员权限运行 Lukit）</div>
                  </div>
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
            </div>
          </>
        )}

        {section === "system" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">运行权限与随宿主自启动</div>
                <div className="page-subtitle">
                  由 Lukit 宿主统一托管 Sidecar 生命周期，宿主退出时自动清理零残留
                </div>
              </div>
            </div>

            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Power size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">随 Lukit 启动自动拉起监控引擎</div>
                    <div className="settings-desc">
                      当前状态：{autostart.enabled ? "已授权自启动（仅拉起 Sidecar，不弹窗）" : "未在宿主设置中开启"}
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn primary"
                  onClick={handleOpenAutostartSettings}
                >
                  前往宿主管理
                </button>
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <ShieldCheck size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">硬件传感器采集权限</div>
                    <div className="settings-desc">
                      当前状态：{privilege.elevated ? "管理员权限（支持完整硬件温度读取）" : "标准用户权限（CPU/内存/网速可用，部分主板传感器受限）"}
                    </div>
                  </div>
                </div>
                <span className={`badge ${privilege.elevated ? "ok" : "warn"}`}>
                  {privilege.elevated ? "已提权" : "标准权限"}
                </span>
              </div>
            </div>
          </>
        )}
      </main>
    </div>
  );
}
