import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import {
  Activity,
  ArrowDown,
  ArrowUp,
  BarChart3,
  Cpu,
  HardDrive,
  Layers,
  Settings,
  ListTree,
  Lock,
  MemoryStick,
  Monitor,
  MousePointerClick,
  RotateCcw,
  ShieldCheck,
  Thermometer,
  TvMinimal,
  Wifi,
} from "lucide-react";
import "./styles.css";
import type {
  FloatingLayout,
  MetricsSnapshot,
  MonitorConfig,
  PrivilegeStatus,
  TaskbarBgMode,
  TaskbarPosition,
  TrafficHistory,
} from "./types";
import { DEFAULT_CONFIG } from "./types";
import { formatBytes, formatSpeed, formatUptime } from "./format";
import {
  createDemoSnapshot,
  createDemoTraffic,
  ensureMonitorSidecar,
  fetchPrivilegeStatus,
  isLukitRuntime,
  loadInitialConfig,
  lukit,
  persistSyncedConfig,
  sendSidecarCommand,
} from "./sdk";
import { SparklineChart } from "./components/SparklineChart";
import { WinToggleSwitch } from "./components/WinToggleSwitch";
import { FluentSelect } from "./components/FluentSelect";

type TabId = "overview" | "processes" | "traffic" | "overlay";
type ProcSortKey = "cpu" | "memory" | "disk";

function parseInitialParams(): { tab: TabId; theme: "dark" | "light" } {
  const params = new URLSearchParams(window.location.search);
  const rawTab = params.get("tab");
  const tab: TabId =
    rawTab === "processes" || rawTab === "traffic" || rawTab === "overlay"
      ? rawTab
      : "overview";
  const rawTheme = params.get("theme");
  const theme: "dark" | "light" = rawTheme === "light" ? "light" : "dark";
  return { tab, theme };
}

function App() {
  const initial = useMemo(() => parseInitialParams(), []);
  const [activeTab, setActiveTab] = useState<TabId>(initial.tab);
  const [theme, setTheme] = useState<"dark" | "light">(initial.theme);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [sidecarAlive, setSidecarAlive] = useState<boolean>(!isLukitRuntime());
  const [snapshot, setSnapshot] = useState<MetricsSnapshot>(() => createDemoSnapshot());
  const [config, setConfig] = useState<MonitorConfig>(DEFAULT_CONFIG);
  const configRef = useRef<MonitorConfig>(DEFAULT_CONFIG);
  useEffect(() => {
    configRef.current = config;
  }, [config]);
  const [traffic, setTraffic] = useState<TrafficHistory>(() => createDemoTraffic());
  const [privilege, setPrivilege] = useState<PrivilegeStatus>({
    elevated: false,
    platform: "windows",
    canReadHardwareSensors: false,
  });
  const [procQuery, setProcQuery] = useState("");
  const [procSort, setProcSort] = useState<ProcSortKey>("cpu");
  const [confirmResetToday, setConfirmResetToday] = useState(false);

  // 同步文档主题
  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  // 初始化 Lukit SDK、Sidecar 与事件订阅
  useEffect(() => {
    let disposed = false;

    const init = async () => {
      const [cfg, priv] = await Promise.all([
        loadInitialConfig(),
        fetchPrivilegeStatus(),
      ]);
      if (disposed) return;
      setConfig(cfg);
      setPrivilege(priv);

      const sid = await ensureMonitorSidecar();
      if (disposed) return;
      setSessionId(sid);
      if (sid) {
        setSidecarAlive(true);
        await sendSidecarCommand(sid, { cmd: "get_state" });
        const params = new URLSearchParams(window.location.search);
        const launchCode = params.get("feature") || params.get("code") || params.get("tab") || "";
        if (launchCode === "settings" || window.location.hash.includes("settings")) {
          await sendSidecarCommand(sid, { cmd: "open_settings" });
        }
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

    const unsubRoute = lukit.onRouteChange((ev) => {
      const target =
        (ev.params?.tab as string | undefined) ||
        ev.route?.replace(/^\//, "") ||
        "";
      if (target === "settings") {
        void ensureMonitorSidecar().then((sid) => {
          if (sid) void sendSidecarCommand(sid, { cmd: "open_settings" });
        });
      } else if (
        target === "overview" ||
        target === "processes" ||
        target === "traffic" ||
        target === "overlay"
      ) {
        setActiveTab(target);
      }
    });

    const unsubInput = lukit.onInput((value) => {
      setProcQuery(value.trim());
      if (value.trim().length > 0) {
        setActiveTab("processes");
      }
    });

    const unsubSidecar = lukit.onSidecarEvent((ev) => {
      if (ev.event === "exit" || ev.event === "restarting") {
        setSidecarAlive(false);
        return;
      }
      if (ev.event === "restarted") {
        setSidecarAlive(true);
        return;
      }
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
          setSidecarAlive(true);
          if (msg.snapshot) setSnapshot(msg.snapshot as MetricsSnapshot);
          if (msg.config) {
            const liveCfg = { ...DEFAULT_CONFIG, ...(msg.config as Partial<MonitorConfig>) };
            configRef.current = liveCfg;
            setConfig(liveCfg);
          }
          if (msg.traffic) setTraffic(msg.traffic as TrafficHistory);
          if (typeof msg.elevated === "boolean") {
            setPrivilege((prev) => ({ ...prev, elevated: msg.elevated as boolean }));
          }
        } else if (msg.type === "monitor:config") {
          if (msg.config) {
            const liveCfg = { ...DEFAULT_CONFIG, ...(msg.config as Partial<MonitorConfig>) };
            configRef.current = liveCfg;
            setConfig(liveCfg);
          }
          if (msg.traffic) setTraffic(msg.traffic as TrafficHistory);
        }
      } catch {
        // ignore non-JSON debug output
      }
    });

    lukit.input.setPlaceholder("输入进程名筛选（自动切换至进程排行）…");

    return () => {
      disposed = true;
      unsubTheme();
      unsubRoute();
      unsubInput();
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
    },
    [sessionId]
  );

  const handleResetToday = useCallback(() => {
    if (!confirmResetToday) {
      setConfirmResetToday(true);
      return;
    }
    setConfirmResetToday(false);
    setTraffic((prev) => ({ ...prev, todayRx: 0, todayTx: 0 }));
    void sendSidecarCommand(sessionId, { cmd: "reset_today_traffic" });
  }, [confirmResetToday, sessionId]);

  const filteredProcesses = useMemo(() => {
    const q = procQuery.toLowerCase();
    const list = snapshot.topProcesses.filter(
      (p) => !q || p.name.toLowerCase().includes(q) || String(p.pid).includes(q)
    );
    return [...list].sort((a, b) => {
      if (procSort === "memory") return b.memoryBytes - a.memoryBytes;
      if (procSort === "disk") {
        return b.diskReadBps + b.diskWriteBps - (a.diskReadBps + a.diskWriteBps);
      }
      return b.cpuPercent - a.cpuPercent;
    });
  }, [snapshot.topProcesses, procQuery, procSort]);

  const netRxHistory = useMemo(
    () => snapshot.history.map((h) => h.rxBps),
    [snapshot.history]
  );
  const netTxHistory = useMemo(
    () => snapshot.history.map((h) => h.txBps),
    [snapshot.history]
  );
  const cpuHistory = useMemo(
    () => snapshot.history.map((h) => h.cpu),
    [snapshot.history]
  );
  const memHistory = useMemo(
    () => snapshot.history.map((h) => h.mem),
    [snapshot.history]
  );

  const maxDailyTotal = useMemo(() => {
    return Math.max(
      1,
      ...traffic.daily.map((d) => d.rxBytes + d.txBytes)
    );
  }, [traffic.daily]);

  const interfaceOptions = useMemo(() => {
    const opts = [
      { value: "all", label: "全部网卡汇总" },
      {
        value: "auto",
        label:
          config.netInterface === "auto" &&
          snapshot.activeInterface &&
          snapshot.activeInterface !== "all"
            ? `自动 (${snapshot.activeInterface})`
            : "自动选最活跃网卡",
      },
    ];
    for (const iface of snapshot.interfaces) {
      opts.push({ value: iface.name, label: iface.name });
    }
    return opts;
  }, [snapshot.interfaces, snapshot.activeInterface, config.netInterface]);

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

  const diskPct =
    snapshot.diskTotalBytes > 0
      ? (snapshot.diskUsedBytes / snapshot.diskTotalBytes) * 100
      : 0;

  return (
    <div className="app-shell">
      {/* 左侧 Fluent 2 导航栏 */}
      <aside className="sidebar">
        <div className="nav-section-label">性能监视器</div>
        <button
          type="button"
          className={`nav-item ${activeTab === "overview" ? "active" : ""}`}
          onClick={() => setActiveTab("overview")}
        >
          <Activity size={15} />
          <span>实时总览</span>
        </button>
        <button
          type="button"
          className={`nav-item ${activeTab === "processes" ? "active" : ""}`}
          onClick={() => setActiveTab("processes")}
        >
          <ListTree size={15} />
          <span>进程排行</span>
        </button>
        <button
          type="button"
          className={`nav-item ${activeTab === "traffic" ? "active" : ""}`}
          onClick={() => setActiveTab("traffic")}
        >
          <BarChart3 size={15} />
          <span>历史流量</span>
        </button>
        <button
          type="button"
          className={`nav-item ${activeTab === "overlay" ? "active" : ""}`}
          onClick={() => setActiveTab("overlay")}
        >
          <Layers size={15} />
          <span>悬浮与托盘</span>
        </button>

        <button
          type="button"
          className="nav-item"
          style={{ marginTop: 6 }}
          onClick={() => {
            if (sessionId && isLukitRuntime()) {
              void sendSidecarCommand(sessionId, { cmd: "open_settings" });
            } else {
              window.open("settings.html", "_blank");
            }
          }}
        >
          <Settings size={15} />
          <span>监控偏好设置</span>
        </button>

        <div className="sidebar-footer">
          <div className="sidecar-pill">
            <span
              className="dot-live"
              style={{
                background: sidecarAlive ? "var(--green)" : "var(--amber)",
              }}
            />
            <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {sidecarAlive ? "Rust 原生引擎运行中" : "正在连接引擎…"}
            </span>
          </div>
          <div style={{ fontSize: "10.5px", color: "var(--text-tertiary)", padding: "0 4px" }}>
            常驻 0 WebView · tiny-skia
          </div>
        </div>
      </aside>

      {/* 右侧主内容工作区 */}
      <main className="content-pane">
        {activeTab === "overview" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">实时性能总览</div>
                <div className="page-subtitle">
                  {snapshot.cpuBrand} · 已运行 {formatUptime(snapshot.uptimeSecs)}
                </div>
              </div>
              <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <span className={`badge ${privilege.elevated ? "ok" : "warn"}`}>
                  <ShieldCheck size={12} />
                  {privilege.elevated ? "硬件传感器已提权" : "标准权限模式"}
                </span>
                <FluentSelect
                  value={config.netInterface}
                  options={interfaceOptions}
                  onChange={(val) => updateConfig({ netInterface: val })}
                />
              </div>
            </div>

            {/* 4 列核心 KPI */}
            <div className="kpi-grid">
              <div className="kpi-card">
                <div className="kpi-head">
                  <span>实时下载</span>
                  <ArrowDown size={14} style={{ color: "var(--green)" }} />
                </div>
                <div className="kpi-value" style={{ color: "var(--green)" }}>
                  {formatSpeed(snapshot.netRxBps, config.speedUnit)}
                </div>
                <div className="kpi-sub">今日累计 {formatBytes(traffic.todayRx)}</div>
              </div>

              <div className="kpi-card">
                <div className="kpi-head">
                  <span>实时上传</span>
                  <ArrowUp size={14} style={{ color: "var(--accent)" }} />
                </div>
                <div className="kpi-value" style={{ color: "var(--accent)" }}>
                  {formatSpeed(snapshot.netTxBps, config.speedUnit)}
                </div>
                <div className="kpi-sub">今日累计 {formatBytes(traffic.todayTx)}</div>
              </div>

              <div className="kpi-card">
                <div className="kpi-head">
                  <span>CPU 占用</span>
                  <Cpu size={14} style={{ color: "var(--accent)" }} />
                </div>
                <div className="kpi-value">{snapshot.cpuUsage.toFixed(1)}%</div>
                <div className="progress-track">
                  <div
                    className="progress-fill"
                    style={{
                      width: `${Math.min(100, snapshot.cpuUsage)}%`,
                      background:
                        snapshot.cpuUsage >= config.cpuAlertThreshold
                          ? "var(--red)"
                          : "var(--accent)",
                    }}
                  />
                </div>
              </div>

              <div className="kpi-card">
                <div className="kpi-head">
                  <span>内存占用</span>
                  <MemoryStick size={14} style={{ color: "var(--amber)" }} />
                </div>
                <div className="kpi-value">{snapshot.memUsage.toFixed(1)}%</div>
                <div className="progress-track">
                  <div
                    className="progress-fill"
                    style={{
                      width: `${Math.min(100, snapshot.memUsage)}%`,
                      background:
                        snapshot.memUsage >= config.memAlertThreshold
                          ? "var(--red)"
                          : "var(--amber)",
                    }}
                  />
                </div>
                <div className="kpi-sub">
                  {formatBytes(snapshot.memUsedBytes)} / {formatBytes(snapshot.memTotalBytes)}
                </div>
              </div>
            </div>

            {/* 实时折线波形图 */}
            <div className="chart-grid">
              <div className="fluent-card">
                <div className="card-row-between">
                  <div className="card-title">
                    <Wifi size={14} style={{ color: "var(--green)" }} />
                    <span>实时网络吞吐</span>
                  </div>
                  <div style={{ display: "flex", gap: 10, fontSize: 11, color: "var(--text-secondary)" }}>
                    <span style={{ color: "var(--green)" }}>● 下载</span>
                    <span style={{ color: "var(--accent)" }}>● 上传</span>
                  </div>
                </div>
                <SparklineChart
                  values={netRxHistory}
                  secondaryValues={netTxHistory}
                  color="var(--green)"
                  secondaryColor="var(--accent)"
                  height={92}
                />
              </div>

              <div className="fluent-card">
                <div className="card-row-between">
                  <div className="card-title">
                    <Cpu size={14} style={{ color: "var(--accent)" }} />
                    <span>CPU 与内存曲线</span>
                  </div>
                  <div style={{ display: "flex", gap: 10, fontSize: 11, color: "var(--text-secondary)" }}>
                    <span style={{ color: "var(--accent)" }}>● CPU</span>
                    <span style={{ color: "var(--amber)" }}>● 内存</span>
                  </div>
                </div>
                <SparklineChart
                  values={cpuHistory}
                  secondaryValues={memHistory}
                  maxVal={100}
                  color="var(--accent)"
                  secondaryColor="var(--amber)"
                  height={92}
                />
              </div>
            </div>

            {/* 逻辑核心负载与磁盘/传感器 */}
            <div className="fluent-card">
              <div className="card-row-between">
                <div className="card-title">
                  <HardDrive size={14} style={{ color: "var(--text-secondary)" }} />
                  <span>多核负载 · 磁盘 IO 与硬件温度</span>
                </div>
                <div style={{ display: "flex", gap: 12, fontSize: 11.5, color: "var(--text-secondary)" }} className="mono">
                  <span>读 {formatSpeed(snapshot.diskReadBps)}</span>
                  <span>写 {formatSpeed(snapshot.diskWriteBps)}</span>
                  <span>磁盘 {diskPct.toFixed(0)}%</span>
                  {snapshot.cpuTempC != null && (
                    <span style={{ color: "var(--amber)", display: "inline-flex", alignItems: "center", gap: 3 }}>
                      <Thermometer size={12} />
                      {snapshot.cpuTempC.toFixed(1)}°C
                    </span>
                  )}
                </div>
              </div>
              <div className="core-grid">
                {snapshot.cpuCores.slice(0, 16).map((usage, idx) => (
                  <div className="core-cell" key={idx}>
                    <div className="core-bar-bg">
                      <div
                        className="core-bar-val"
                        style={{
                          height: `${Math.max(4, Math.min(100, usage))}%`,
                          background:
                            usage >= 85 ? "var(--red)" : usage >= 60 ? "var(--amber)" : "var(--accent)",
                        }}
                      />
                    </div>
                    <div className="core-label">
                      C{idx} · {Math.round(usage)}%
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </>
        )}

        {activeTab === "processes" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">Top 进程资源排行</div>
                <div className="page-subtitle">
                  支持通过 Lukit 顶部搜索框实时过滤进程名或 PID
                </div>
              </div>
              <div className="segmented">
                <button
                  type="button"
                  className={`segmented-btn ${procSort === "cpu" ? "active" : ""}`}
                  onClick={() => setProcSort("cpu")}
                >
                  按 CPU
                </button>
                <button
                  type="button"
                  className={`segmented-btn ${procSort === "memory" ? "active" : ""}`}
                  onClick={() => setProcSort("memory")}
                >
                  按内存
                </button>
                <button
                  type="button"
                  className={`segmented-btn ${procSort === "disk" ? "active" : ""}`}
                  onClick={() => setProcSort("disk")}
                >
                  按磁盘 IO
                </button>
              </div>
            </div>

            <div className="fluent-card">
              <div className="card-row-between">
                <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                  共显示 {filteredProcesses.length} 个活跃进程
                  {procQuery ? `（筛选词：“${procQuery}”）` : ""}
                </span>
                {procQuery && (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => {
                      setProcQuery("");
                      if (isLukitRuntime()) lukit.input.clear();
                    }}
                  >
                    清除筛选
                  </button>
                )}
              </div>
              <table className="proc-table">
                <thead>
                  <tr>
                    <th>进程名称</th>
                    <th>PID</th>
                    <th>CPU</th>
                    <th>内存占用</th>
                    <th>磁盘读 / 写</th>
                  </tr>
                </thead>
                <tbody>
                  {filteredProcesses.map((p) => (
                    <tr key={p.pid}>
                      <td style={{ fontWeight: 500 }}>{p.name}</td>
                      <td className="mono" style={{ color: "var(--text-tertiary)" }}>
                        {p.pid}
                      </td>
                      <td
                        className="mono"
                        style={{
                          color:
                            p.cpuPercent >= 20 ? "var(--amber)" : "var(--text-primary)",
                        }}
                      >
                        {p.cpuPercent.toFixed(1)}%
                      </td>
                      <td className="mono">{formatBytes(p.memoryBytes)}</td>
                      <td className="mono" style={{ color: "var(--text-secondary)" }}>
                        {formatSpeed(p.diskReadBps)} / {formatSpeed(p.diskWriteBps)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}

        {activeTab === "traffic" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">历史流量统计</div>
                <div className="page-subtitle">
                  由 Rust Sidecar 本地持久化记录，按自然日自动归档近 31 天流量
                </div>
              </div>
              <div style={{ display: "flex", gap: 6 }}>
                {confirmResetToday && (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setConfirmResetToday(false)}
                  >
                    取消
                  </button>
                )}
                <button
                  type="button"
                  className={`btn ${confirmResetToday ? "danger" : ""}`}
                  onClick={handleResetToday}
                >
                  <RotateCcw size={13} />
                  <span>{confirmResetToday ? "确认清零今日流量" : "重置今日流量"}</span>
                </button>
              </div>
            </div>

            <div className="kpi-grid">
              <div className="kpi-card">
                <div className="kpi-head">
                  <span>今日下载</span>
                  <ArrowDown size={14} style={{ color: "var(--green)" }} />
                </div>
                <div className="kpi-value" style={{ color: "var(--green)" }}>
                  {formatBytes(traffic.todayRx)}
                </div>
                <div className="kpi-sub">{traffic.todayDate}</div>
              </div>
              <div className="kpi-card">
                <div className="kpi-head">
                  <span>今日上传</span>
                  <ArrowUp size={14} style={{ color: "var(--accent)" }} />
                </div>
                <div className="kpi-value" style={{ color: "var(--accent)" }}>
                  {formatBytes(traffic.todayTx)}
                </div>
                <div className="kpi-sub">{traffic.todayDate}</div>
              </div>
              <div className="kpi-card">
                <div className="kpi-head">
                  <span>近 31 天下载</span>
                  <ArrowDown size={14} style={{ color: "var(--green)" }} />
                </div>
                <div className="kpi-value">{formatBytes(traffic.monthRx)}</div>
                <div className="kpi-sub">累计下行总量</div>
              </div>
              <div className="kpi-card">
                <div className="kpi-head">
                  <span>近 31 天上传</span>
                  <ArrowUp size={14} style={{ color: "var(--accent)" }} />
                </div>
                <div className="kpi-value">{formatBytes(traffic.monthTx)}</div>
                <div className="kpi-sub">累计上行总量</div>
              </div>
            </div>

            <div className="fluent-card">
              <div className="card-row-between">
                <div className="card-title">
                  <BarChart3 size={14} style={{ color: "var(--accent)" }} />
                  <span>近 14 天每日流量分布</span>
                </div>
                <div style={{ display: "flex", gap: 10, fontSize: 11, color: "var(--text-secondary)" }}>
                  <span style={{ color: "var(--green)" }}>■ 下载</span>
                  <span style={{ color: "var(--accent)" }}>■ 上传</span>
                </div>
              </div>
              <div className="bar-chart">
                {traffic.daily.slice(-14).map((d) => {
                  const total = d.rxBytes + d.txBytes;
                  const hPct = Math.max(8, (total / maxDailyTotal) * 100);
                  const txRatio = total > 0 ? (d.txBytes / total) * 100 : 0;
                  return (
                    <div
                      className="bar-col"
                      key={d.date}
                      title={`${d.date}  ↓${formatBytes(d.rxBytes)}  ↑${formatBytes(d.txBytes)}`}
                    >
                      <div className="bar-stack" style={{ height: `${hPct}%` }}>
                        <div className="bar-tx" style={{ height: `${txRatio}%` }} />
                        <div className="bar-rx" style={{ height: `${100 - txRatio}%` }} />
                      </div>
                      <span className="bar-date">{d.date.slice(5)}</span>
                    </div>
                  );
                })}
              </div>
            </div>

            <div className="fluent-card">
              <div className="card-title">
                <Wifi size={14} style={{ color: "var(--text-secondary)" }} />
                <span>活跃网卡接口</span>
              </div>
              <table className="proc-table">
                <thead>
                  <tr>
                    <th>网卡名称</th>
                    <th>实时下载</th>
                    <th>实时上传</th>
                    <th>开机累计下载</th>
                    <th>开机累计上传</th>
                  </tr>
                </thead>
                <tbody>
                  {snapshot.interfaces.map((iface) => (
                    <tr key={iface.name}>
                      <td style={{ fontWeight: 500 }}>{iface.name}</td>
                      <td className="mono" style={{ color: "var(--green)" }}>
                        {formatSpeed(iface.rxBps, config.speedUnit)}
                      </td>
                      <td className="mono" style={{ color: "var(--accent)" }}>
                        {formatSpeed(iface.txBps, config.speedUnit)}
                      </td>
                      <td className="mono">{formatBytes(iface.totalRx)}</td>
                      <td className="mono">{formatBytes(iface.totalTx)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}

        {activeTab === "overlay" && (
          <>
            <div className="page-header">
              <div>
                <div className="page-title">原生悬浮窗与任务栏条</div>
                <div className="page-subtitle">
                  由 Rust Sidecar 使用 tiny-skia 原生矢量绘制，无需常驻 WebView（后台仅约 6 MB 内存）
                </div>
              </div>
              <div className="segmented">
                {(
                  [
                    ["compact", "紧凑 2×2"],
                    ["detailed", "详细 4 行"],
                    ["horizontal", "横向单行"],
                  ] as Array<[FloatingLayout, string]>
                ).map(([layout, label]) => (
                  <button
                    key={layout}
                    type="button"
                    className={`segmented-btn ${config.floatingLayout === layout ? "active" : ""}`}
                    onClick={() => updateConfig({ floatingLayout: layout })}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>

            {/* 实时预览台 */}
            <div className="preview-stage">
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 16, flexWrap: "wrap" }}>
                <div>
                  <div style={{ fontSize: 11, color: "var(--text-tertiary)", marginBottom: 6 }}>
                    桌面悬浮窗预览（透明度 {Math.round(config.opacity * 100)}%）
                  </div>
                  <div
                    className="native-capsule mono"
                    style={{ opacity: config.opacity }}
                  >
                    {config.floatingLayout === "horizontal" ? (
                      <div style={{ display: "flex", gap: 14, fontSize: 12, alignItems: "center" }}>
                        <span style={{ color: "var(--accent)" }}>
                          ↑ {formatSpeed(snapshot.netTxBps, config.speedUnit)}
                        </span>
                        <span style={{ color: "var(--green)" }}>
                          ↓ {formatSpeed(snapshot.netRxBps, config.speedUnit)}
                        </span>
                        <span>CPU {Math.round(snapshot.cpuUsage)}%</span>
                        <span>MEM {Math.round(snapshot.memUsage)}%</span>
                      </div>
                    ) : config.floatingLayout === "detailed" ? (
                      <div style={{ display: "grid", gridTemplateColumns: "48px 104px", rowGap: 4, fontSize: 12 }}>
                        <span style={{ color: "var(--accent)" }}>上传</span>
                        <span style={{ textAlign: "right", color: "var(--accent)" }}>
                          {formatSpeed(snapshot.netTxBps, config.speedUnit)}
                        </span>
                        <span style={{ color: "var(--green)" }}>下载</span>
                        <span style={{ textAlign: "right", color: "var(--green)" }}>
                          {formatSpeed(snapshot.netRxBps, config.speedUnit)}
                        </span>
                        <span style={{ color: "var(--text-secondary)" }}>CPU</span>
                        <span style={{ textAlign: "right" }}>
                          {snapshot.cpuUsage.toFixed(1)}%
                        </span>
                        <span style={{ color: "var(--text-secondary)" }}>内存</span>
                        <span style={{ textAlign: "right" }}>
                          {snapshot.memUsage.toFixed(1)}%
                        </span>
                      </div>
                    ) : (
                      <div style={{ display: "grid", gridTemplateColumns: "auto auto", columnGap: 16, rowGap: 4, fontSize: 12 }}>
                        <span style={{ color: "var(--accent)" }}>
                          ↑ {formatSpeed(snapshot.netTxBps, config.speedUnit)}
                        </span>
                        <span>CPU {Math.round(snapshot.cpuUsage)}%</span>
                        <span style={{ color: "var(--green)" }}>
                          ↓ {formatSpeed(snapshot.netRxBps, config.speedUnit)}
                        </span>
                        <span>MEM {Math.round(snapshot.memUsage)}%</span>
                      </div>
                    )}
                  </div>
                </div>

                <div style={{ flex: 1, minWidth: 260 }}>
                  <div style={{ fontSize: 11, color: "var(--text-tertiary)", marginBottom: 6 }}>
                    Windows 任务栏贴合条预览（
                    {config.taskbarPosition === "left"
                      ? "任务栏最左侧"
                      : config.taskbarPosition === "custom"
                      ? "自由拖拽定位"
                      : "系统托盘左侧"}
                    · {config.taskbarBgMode === "transparent" ? "透明背景" : config.taskbarBgMode === "custom" ? `自定义 ${Math.round(config.taskbarBgOpacity * 100)}%` : "主题底色"}）
                  </div>
                  <div
                    className="native-taskbar-mock"
                    style={{
                      justifyContent:
                        config.taskbarPosition === "left" ? "space-between" : "flex-end",
                    }}
                  >
                    <div className="taskbar-strip-mock" style={taskbarPreviewStyle}>
                      <span style={{ color: "#68C6F8" }}>
                        ↑ {formatSpeed(snapshot.netTxBps, config.speedUnit)}
                      </span>
                      <span>CPU {Math.round(snapshot.cpuUsage)}%</span>
                      <span style={{ color: "#34D399" }}>
                        ↓ {formatSpeed(snapshot.netRxBps, config.speedUnit)}
                      </span>
                      <span>MEM {Math.round(snapshot.memUsage)}%</span>
                    </div>
                    <span className="mono" style={{ fontSize: 11, opacity: 0.72 }}>
                      14:25
                    </span>
                  </div>
                </div>
              </div>
            </div>

            {/* 快捷开关卡片 */}
            <div className="settings-stack">
              <div className="settings-card">
                <div className="settings-card-left">
                  <Monitor size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">显示桌面悬浮窗</div>
                    <div className="settings-desc">
                      置顶显示实时网速与资源占用，右键可快捷切换布局或打开主面板
                    </div>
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
                    <div className="settings-label">显示任务栏监控条</div>
                    <div className="settings-desc">
                      支持贴合任务栏最左侧、托盘左侧或自由拖拽定位（支持 DPI 缩放自适应）
                    </div>
                  </div>
                </div>
                <WinToggleSwitch
                  checked={config.showTaskbar}
                  onChange={(v) => updateConfig({ showTaskbar: v })}
                />
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Layers size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">任务栏监控条位置与水平偏移</div>
                    <div className="settings-desc">
                      选择「自由拖拽」时可直接按住任务栏条拖放到任意位置；左/右贴合支持像素偏移微调
                    </div>
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", justifyContent: "flex-end" }}>
                  <div className="segmented">
                    {(
                      [
                        ["left", "最左侧"],
                        ["right", "托盘左侧"],
                        ["custom", "自由拖拽"],
                      ] as Array<[TaskbarPosition, string]>
                    ).map(([pos, label]) => (
                      <button
                        key={pos}
                        type="button"
                        className={`segmented-btn ${config.taskbarPosition === pos ? "active" : ""}`}
                        onClick={() => updateConfig({ taskbarPosition: pos })}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                  {config.taskbarPosition !== "custom" && (
                    <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                      <span style={{ fontSize: 11, color: "var(--text-tertiary)" }}>偏移</span>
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
                      <span style={{ fontSize: 11, color: "var(--text-tertiary)" }}>px</span>
                    </div>
                  )}
                </div>
              </div>

              <div className="settings-card">
                <div className="settings-card-left">
                  <Monitor size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">任务栏监控条背景色与透明度</div>
                    <div className="settings-desc">
                      可设为完全透明直接融于任务栏，或自定义底色与不透明度（当前 {config.taskbarBgMode === "transparent" ? "完全透明" : `${Math.round(config.taskbarBgOpacity * 100)}%`}）
                    </div>
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", justifyContent: "flex-end" }}>
                  <div className="segmented">
                    {(
                      [
                        ["transparent", "完全透明"],
                        ["auto", "跟随主题"],
                        ["custom", "自定义"],
                      ] as Array<[TaskbarBgMode, string]>
                    ).map(([mode, label]) => (
                      <button
                        key={mode}
                        type="button"
                        className={`segmented-btn ${config.taskbarBgMode === mode ? "active" : ""}`}
                        onClick={() =>
                          updateConfig({
                            taskbarBgMode: mode,
                            taskbarBgOpacity:
                              mode === "transparent"
                                ? 0
                                : config.taskbarBgOpacity <= 0.01
                                ? 0.82
                                : config.taskbarBgOpacity,
                          })
                        }
                      >
                        {label}
                      </button>
                    ))}
                  </div>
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
                  <MousePointerClick size={16} className="settings-icon" />
                  <div>
                    <div className="settings-label">鼠标穿透（按住 Ctrl 临时交互）</div>
                    <div className="settings-desc">
                      开启后点击直接穿透至底层窗口，按住 Ctrl 键即可拖拽或右键打开菜单
                    </div>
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
                    <div className="settings-label">锁定悬浮窗位置与全屏避让</div>
                    <div className="settings-desc">
                      全屏游戏/视频播放时自动隐藏悬浮窗，退出全屏后即时恢复
                    </div>
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
                  <FluentSelect
                    value={config.taskbarMonitor}
                    options={[
                      { value: "primary", label: "主屏任务栏" },
                      { value: "secondary", label: "副屏任务栏" },
                    ]}
                    onChange={(val) =>
                      updateConfig({
                        taskbarMonitor: val === "secondary" ? "secondary" : "primary",
                      })
                    }
                  />
                  <WinToggleSwitch
                    checked={config.hideOnFullscreen}
                    onChange={(v) => updateConfig({ hideOnFullscreen: v })}
                  />
                </div>
              </div>
            </div>
          </>
        )}
      </main>
    </div>
  );
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
