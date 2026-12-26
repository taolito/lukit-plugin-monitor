import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import {
  Activity,
  ArrowDown,
  ArrowUp,
  BarChart3,
  Cpu,
  HardDrive,
  ListTree,
  MemoryStick,
  RotateCcw,
  ShieldCheck,
  Thermometer,
  Wifi,
} from "lucide-react";
import "./styles.css";
import type {
  MetricsSnapshot,
  MonitorConfig,
  PrivilegeStatus,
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
import { FluentSelect } from "./components/FluentSelect";
import { SettingsApp } from "./SettingsApp";

type TabId = "overview" | "processes" | "traffic";
type ProcSortKey = "cpu" | "memory" | "disk";

function parseInitialParams(): { tab: TabId; theme: "dark" | "light" } {
  const params = new URLSearchParams(window.location.search);
  const rawTab = params.get("tab");
  const tab: TabId =
    rawTab === "processes" || rawTab === "traffic"
      ? rawTab
      : "overview";
  const rawTheme = params.get("theme");
  const theme: "dark" | "light" = rawTheme === "light" ? "light" : "dark";
  return { tab, theme };
}

function DashboardApp() {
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
      if (
        target === "overview" ||
        target === "processes" ||
        target === "traffic"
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

      </main>
    </div>
  );
}

function isSettingsInitial(): boolean {
  const params = new URLSearchParams(window.location.search);
  const code = params.get("feature") || params.get("code") || params.get("tab") || "";
  return code === "settings" || window.location.hash.includes("settings");
}

function RootRouter() {
  const [mode, setMode] = useState<"dashboard" | "settings">(() =>
    isSettingsInitial() ? "settings" : "dashboard"
  );

  useEffect(() => {
    if (!isLukitRuntime()) return;

    const unsubEnter = lukit.onEnter((ev) => {
      const feature = (ev.featureCode || "").trim();
      const route = (ev.route || "").replace(/^\/+/, "");
      const rawTab = (ev.params as Record<string, unknown> | null | undefined)?.tab;
      const tabParam = typeof rawTab === "string" ? rawTab : "";
      if (feature === "settings" || route === "settings" || tabParam === "settings") {
        setMode("settings");
      } else {
        setMode("dashboard");
      }
    });

    const unsubRoute = lukit.onRouteChange((ev) => {
      const route = (ev.route || "").replace(/^\/+/, "");
      const rawTab = (ev.params as Record<string, unknown> | null | undefined)?.tab;
      const tabParam = typeof rawTab === "string" ? rawTab : "";
      if (route === "settings" || tabParam === "settings") {
        setMode("settings");
      } else if (route === "overview" || route === "processes" || route === "traffic" || tabParam) {
        setMode("dashboard");
      }
    });

    return () => {
      unsubEnter();
      unsubRoute();
    };
  }, []);

  return mode === "settings" ? <SettingsApp /> : <DashboardApp />;
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <RootRouter />
  </React.StrictMode>
);
