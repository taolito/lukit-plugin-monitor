import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Bell,
  Gauge,
  Layers,
  LayoutGrid,
  Lock,
  Monitor,
  MousePointerClick,
  Pin,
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
import { formatSpeed } from "./format";
import { createDemoSnapshot, isLukitRuntime, lukit } from "./sdk";
import { useMonitorSession, type MonitorSession } from "./useMonitorSession";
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
const DEFAULT_SLOTS: DisplayMetricKey[] = ["net_up", "net_down", "cpu", "mem"];

const METRIC_SELECT_OPTIONS = DISPLAY_METRIC_OPTIONS.map((o) => ({
  value: o.value,
  label: o.label,
}));
const FLOATING_LAYOUT_OPTIONS = [
  { value: "compact", label: "紧凑 2×2" },
  { value: "detailed", label: "详细 4 行" },
  { value: "horizontal", label: "横向单行" },
];
const TASKBAR_LAYOUT_OPTIONS = [
  { value: "standard", label: "双行标准" },
  { value: "net_only", label: "仅网速" },
  { value: "horizontal", label: "单行横向" },
];
const TASKBAR_POSITION_OPTIONS = [
  { value: "left", label: "最左侧" },
  { value: "right", label: "托盘左侧" },
  { value: "custom", label: "自由拖拽" },
];
const TASKBAR_MONITOR_OPTIONS = [
  { value: "primary", label: "主屏" },
  { value: "secondary", label: "副屏" },
];
const TASKBAR_BG_MODE_OPTIONS = [
  { value: "transparent", label: "透明" },
  { value: "auto", label: "跟随主题" },
  { value: "custom", label: "自定义" },
];
const REFRESH_INTERVAL_OPTIONS = [
  { value: "500", label: "500 ms" },
  { value: "1000", label: "1000 ms" },
  { value: "2000", label: "2000 ms" },
  { value: "5000", label: "5000 ms" },
];
const SPEED_UNIT_OPTIONS = [
  { value: "bytes", label: "MB/s (字节)" },
  { value: "bits", label: "Mb/s (比特)" },
];

function defaultPrefixFor(metric: DisplayMetricKey): string {
  return (
    DISPLAY_METRIC_OPTIONS.find((o) => o.value === metric)?.defaultPrefix ??
    metric.toUpperCase()
  );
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
        value: formatSpeed(snap.diskReadBps + snap.diskWriteBps, "bytes"),
      };
    case "cpu_temp":
      return {
        prefix: custom || "TMP",
        value: snap.cpuTempC != null ? `${Math.round(snap.cpuTempC)}°C` : "--°C",
      };
  }
}

function parseInitialSection(): SectionId {
  const rawSec = new URLSearchParams(window.location.search).get("section");
  return rawSec === "sampling" || rawSec === "alerts" || rawSec === "system"
    ? rawSec
    : "overlay";
}

/** 支持删空重填的受控数字输入框，仅在合法或失焦时提交 clamp 后的数值 */
function NumberInput({
  value,
  min,
  max,
  step = 1,
  onCommit,
}: {
  value: number;
  min: number;
  max: number;
  step?: number;
  onCommit: (next: number) => void;
}) {
  const [draft, setDraft] = useState(String(value));
  const focusedRef = useRef(false);

  useEffect(() => {
    if (!focusedRef.current) {
      setDraft(String(value));
    }
  }, [value]);

  const commit = (raw: string) => {
    const parsed = Number(raw);
    if (!raw.trim() || !Number.isFinite(parsed)) {
      setDraft(String(value));
      return;
    }
    const clamped = Math.min(max, Math.max(min, Math.round(parsed)));
    setDraft(String(clamped));
    if (clamped !== value) onCommit(clamped);
  };

  return (
    <input
      type="number"
      className="num-input"
      min={min}
      max={max}
      step={step}
      value={draft}
      onFocus={() => {
        focusedRef.current = true;
      }}
      onChange={(e) => {
        const nextRaw = e.target.value;
        setDraft(nextRaw);
        const parsed = Number(nextRaw);
        if (nextRaw.trim() !== "" && Number.isFinite(parsed) && parsed >= min && parsed <= max) {
          onCommit(Math.round(parsed));
        }
      }}
      onBlur={(e) => {
        focusedRef.current = false;
        commit(e.target.value);
      }}
    />
  );
}

function SettingsView({
  session,
  onBack,
}: {
  session: MonitorSession;
  onBack?: () => void;
}) {
  const { config, snapshot, privilege, autostart, savedNotice, updateConfig } = session;
  const [section, setSection] = useState<SectionId>(parseInitialSection);
  const runtime = isLukitRuntime();
  const demoSnapRef = useRef<MetricsSnapshot | null>(null);
  const previewSnap = useMemo(() => {
    if (section !== "overlay") return null;
    if (snapshot) return snapshot;
    if (runtime) return null;
    if (!demoSnapRef.current) demoSnapRef.current = createDemoSnapshot();
    return demoSnapRef.current;
  }, [section, snapshot, runtime]);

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
      const pr = parseInt(hex.slice(0, 2), 16);
      const pg = parseInt(hex.slice(2, 4), 16);
      const pb = parseInt(hex.slice(4, 6), 16);
      const r = Number.isNaN(pr) ? 20 : pr;
      const g = Number.isNaN(pg) ? 22 : pg;
      const b = Number.isNaN(pb) ? 26 : pb;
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
      : DEFAULT_SLOTS;

  const previewSlots = useMemo(() => {
    if (section !== "overlay" || !previewSnap) return [];
    return activeSlots.map((m) => resolvePreviewSlot(m, previewSnap, config));
  }, [section, activeSlots, previewSnap, config]);

  // 稳定化网卡列表引用，仅在网卡名称列表变化时更新
  const interfaceKey = snapshot ? snapshot.interfaces.map((i) => i.name).join("\0") : "";
  const activeInterface = snapshot?.activeInterface ?? "auto";

  return (
    <div className="app-shell">
      <aside className="sidebar">
        {onBack && (
          <button type="button" className="nav-back-btn" onClick={onBack}>
            <ArrowLeft size={14} />
            <span>返回监控</span>
          </button>
        )}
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
              {previewSlots.length === 4 ? (
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  gap: 16,
                  flexWrap: "wrap",
                }}
              >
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
                      <div
                        style={{
                          display: "grid",
                          gridTemplateColumns: "auto 104px",
                          columnGap: 12,
                          rowGap: 4,
                          fontSize: 12,
                        }}
                      >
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
                      <div
                        style={{
                          display: "grid",
                          gridTemplateColumns: "auto auto",
                          columnGap: 16,
                          rowGap: 4,
                          fontSize: 12,
                        }}
                      >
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
              ) : (
                <div
                  style={{
                    minHeight: 54,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    fontSize: 12,
                    color: "var(--text-tertiary)",
                  }}
                >
                  等待实时采样数据…
                </div>
              )}
            </div>
          </>
        )}

        <SettingsFormPane
          section={section}
          config={config}
          interfaceKey={interfaceKey}
          activeInterface={activeInterface}
          privilege={privilege}
          autostart={autostart}
          updateConfig={updateConfig}
          onOpenAutostartSettings={handleOpenAutostartSettings}
        />
      </main>
    </div>
  );
}

interface SettingsFormPaneProps {
  section: SectionId;
  config: MonitorConfig;
  interfaceKey: string;
  activeInterface: string;
  privilege: PrivilegeStatus;
  autostart: AutostartStatus;
  updateConfig: MonitorSession["updateConfig"];
  onOpenAutostartSettings: () => void;
}

const SettingsFormPane = memo(function SettingsFormPane({
  section,
  config,
  interfaceKey,
  activeInterface,
  privilege,
  autostart,
  updateConfig,
  onOpenAutostartSettings: handleOpenAutostartSettings,
}: SettingsFormPaneProps) {
  const activeSlots: DisplayMetricKey[] =
    Array.isArray(config.displaySlots) && config.displaySlots.length === 4
      ? config.displaySlots
      : DEFAULT_SLOTS;
  const interfaceNames = useMemo(
    () => (interfaceKey ? interfaceKey.split("\0") : []),
    [interfaceKey]
  );
  const netInterfaceOptions = useMemo(
    () => [
      {
        value: "auto",
        label:
          config.netInterface === "auto" && activeInterface && activeInterface !== "all"
            ? `自动 (${activeInterface})`
            : "自动",
      },
      { value: "all", label: "全部汇总" },
      ...interfaceNames.map((name) => ({ value: name, label: name })),
    ],
    [config.netInterface, activeInterface, interfaceNames]
  );

  return (
    <>
      {section === "overlay" && (

            <div className="settings-stack">
              <div className={`settings-group ${config.showFloating ? "expanded" : ""}`}>
                <div className="settings-group-header">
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
                  <div className="settings-group-children">
                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Pin size={14} className="settings-icon" />
                        <div className="settings-sub-label">悬浮窗置顶</div>
                      </div>
                      <WinToggleSwitch
                        checked={config.alwaysOnTop}
                        onChange={(v) => updateConfig({ alwaysOnTop: v })}
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Monitor size={14} className="settings-icon" />
                        <div>
                          <div className="settings-sub-label">靠边缩为圆球</div>
                          <div className="settings-desc">拖至左右边缘收缩，拖离恢复</div>
                        </div>
                      </div>
                      <WinToggleSwitch
                        checked={config.edgeDockBall}
                        onChange={(v) => updateConfig({ edgeDockBall: v })}
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Sliders size={14} className="settings-icon" />
                        <div className="settings-sub-label">悬浮窗布局</div>
                      </div>
                      <FluentSelect
                        value={config.floatingLayout}
                        options={FLOATING_LAYOUT_OPTIONS}
                        onChange={(v) => updateConfig({ floatingLayout: v as FloatingLayout })}
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Layers size={14} className="settings-icon" />
                        <div>
                          <div className="settings-sub-label">不透明度</div>
                          <div className="settings-desc">{Math.round(config.opacity * 100)}%</div>
                        </div>
                      </div>
                      <input
                        type="range"
                        className="range-input"
                        min={35}
                        max={100}
                        value={Math.round(config.opacity * 100)}
                        onChange={(e) =>
                          updateConfig(
                            { opacity: Number(e.target.value) / 100 },
                            { debounceMs: 120 }
                          )
                        }
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <MousePointerClick size={14} className="settings-icon" />
                        <div>
                          <div className="settings-sub-label">鼠标穿透</div>
                          <div className="settings-desc">按住 Ctrl 可临时操作</div>
                        </div>
                      </div>
                      <WinToggleSwitch
                        checked={config.clickThrough}
                        onChange={(v) => updateConfig({ clickThrough: v })}
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Lock size={14} className="settings-icon" />
                        <div className="settings-sub-label">锁定位置</div>
                      </div>
                      <WinToggleSwitch
                        checked={config.lockPosition}
                        onChange={(v) => updateConfig({ lockPosition: v })}
                      />
                    </div>
                  </div>
                )}
              </div>

              <div className={`settings-group ${config.showTaskbar ? "expanded" : ""}`}>
                <div className="settings-group-header">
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
                  <div className="settings-group-children">
                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <LayoutGrid size={14} className="settings-icon" />
                        <div className="settings-sub-label">任务栏样式</div>
                      </div>
                      <FluentSelect
                        value={config.taskbarLayout}
                        options={TASKBAR_LAYOUT_OPTIONS}
                        onChange={(v) => updateConfig({ taskbarLayout: v as TaskbarLayout })}
                      />
                    </div>

                    <div className="settings-sub-item">
                      <div className="settings-sub-row">
                        <div className="settings-card-left">
                          <Sliders size={14} className="settings-icon" />
                          <div className="settings-sub-label">任务栏位置</div>
                        </div>
                        <FluentSelect
                          value={config.taskbarPosition}
                          options={TASKBAR_POSITION_OPTIONS}
                          onChange={(v) => updateConfig({ taskbarPosition: v as TaskbarPosition })}
                        />
                      </div>
                      {config.taskbarPosition !== "custom" && (
                        <div className="settings-sub-nested">
                          <div className="settings-sub-nested-row">
                            <div className="settings-sub-nested-label">水平偏移 (px)</div>
                            <NumberInput
                              value={config.taskbarOffsetX}
                              min={-400}
                              max={1200}
                              step={4}
                              onCommit={(v) =>
                                updateConfig({ taskbarOffsetX: v }, { debounceMs: 120 })
                              }
                            />
                          </div>
                        </div>
                      )}
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Monitor size={14} className="settings-icon" />
                        <div className="settings-sub-label">所在显示器</div>
                      </div>
                      <FluentSelect
                        value={config.taskbarMonitor}
                        options={TASKBAR_MONITOR_OPTIONS}
                        onChange={(v) =>
                          updateConfig({
                            taskbarMonitor: v === "secondary" ? "secondary" : "primary",
                          })
                        }
                      />
                    </div>

                    <div className="settings-sub-item">
                      <div className="settings-sub-row">
                        <div className="settings-card-left">
                          <Layers size={14} className="settings-icon" />
                          <div className="settings-sub-label">任务栏背景</div>
                        </div>
                        <FluentSelect
                          value={config.taskbarBgMode}
                          options={TASKBAR_BG_MODE_OPTIONS}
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
                      </div>
                      {config.taskbarBgMode === "custom" && (
                        <div className="settings-sub-nested">
                          <div className="settings-sub-nested-row">
                            <div>
                              <div className="settings-sub-nested-label">自定义颜色与不透明度</div>
                              <div className="settings-desc">
                                {config.taskbarBgColor.toUpperCase()} ·{" "}
                                {Math.round(config.taskbarBgOpacity * 100)}%
                              </div>
                            </div>
                            <div className="settings-inline-controls">
                              <input
                                type="color"
                                className="color-input"
                                aria-label="自定义任务栏背景颜色"
                                value={config.taskbarBgColor}
                                onChange={(e) =>
                                  updateConfig(
                                    { taskbarBgColor: e.target.value },
                                    { debounceMs: 120 }
                                  )
                                }
                              />
                              <input
                                type="range"
                                className="range-input"
                                aria-label="自定义任务栏背景不透明度"
                                min={0}
                                max={100}
                                value={Math.round(config.taskbarBgOpacity * 100)}
                                onChange={(e) =>
                                  updateConfig(
                                    { taskbarBgOpacity: Number(e.target.value) / 100 },
                                    { debounceMs: 120 }
                                  )
                                }
                              />
                            </div>
                          </div>
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Monitor size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">独立托盘图标</div>
                    <div className="settings-desc">悬停显示实时网速与负载摘要</div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.showTrayIcon}
                  onChange={(v) => updateConfig({ showTrayIcon: v })}
                />
              </div>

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
                        displaySlots: [...DEFAULT_SLOTS],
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
                    const metric = activeSlots[idx];
                    const customLabel = (config.metricLabels ?? {})[metric] ?? "";
                    return (
                      <div key={idx} className="slot-editor-item">
                        <div className="slot-editor-pos">{SLOT_LABELS[idx]}</div>
                        <div className="slot-editor-controls">
                          <FluentSelect
                            value={metric}
                            options={METRIC_SELECT_OPTIONS}
                            onChange={(nextMetric) => {
                              const updated = [...activeSlots] as DisplayMetricKey[];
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
                              updateConfig({ metricLabels: nextLabels }, { debounceMs: 180 });
                            }}
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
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
                  options={REFRESH_INTERVAL_OPTIONS}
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
                  options={SPEED_UNIT_OPTIONS}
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
                  options={netInterfaceOptions}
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
              <div className={`settings-group ${config.alertEnabled ? "expanded" : ""}`}>
                <div className="settings-group-header">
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
                  <div className="settings-group-children">
                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Gauge size={14} className="settings-icon" />
                        <div className="settings-sub-label">CPU 阈值 (%)</div>
                      </div>
                      <NumberInput
                        value={config.cpuAlertThreshold}
                        min={50}
                        max={100}
                        onCommit={(v) =>
                          updateConfig({ cpuAlertThreshold: v }, { debounceMs: 120 })
                        }
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Gauge size={14} className="settings-icon" />
                        <div className="settings-sub-label">内存阈值 (%)</div>
                      </div>
                      <NumberInput
                        value={config.memAlertThreshold}
                        min={50}
                        max={100}
                        onCommit={(v) =>
                          updateConfig({ memAlertThreshold: v }, { debounceMs: 120 })
                        }
                      />
                    </div>

                    <div className="settings-sub-row">
                      <div className="settings-card-left">
                        <Gauge size={14} className="settings-icon" />
                        <div className="settings-sub-label">温度阈值 (°C)</div>
                      </div>
                      <NumberInput
                        value={config.tempAlertThreshold}
                        min={50}
                        max={110}
                        onCommit={(v) =>
                          updateConfig({ tempAlertThreshold: v }, { debounceMs: 120 })
                        }
                      />
                    </div>
                  </div>
                )}
              </div>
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
    </>
  );
});

function StandaloneSettings() {
  const session = useMonitorSession("lite");
  return <SettingsView session={session} />;
}

export function SettingsApp({
  session,
  onBack,
}: {
  session?: MonitorSession;
  onBack?: () => void;
}) {
  if (session) return <SettingsView session={session} onBack={onBack} />;
  return <StandaloneSettings />;
}
