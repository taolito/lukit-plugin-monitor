import React, { useCallback, useEffect, useMemo, useState } from "react";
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
  Settings,
  ShieldCheck,
  Thermometer,
  Wifi,
} from "lucide-react";
import "./styles.css";
import { formatBytes, formatSpeed, formatUptime } from "./format";
import { isLukitRuntime, lukit } from "./sdk";
import { useMonitorSession, type MonitorSession } from "./useMonitorSession";
import { SparklineChart } from "./components/SparklineChart";
import { FluentSelect } from "./components/FluentSelect";
import { SettingsApp } from "./SettingsApp";

type TabId = "overview" | "processes" | "traffic";
type ProcSortKey = "cpu" | "memory" | "disk";

function parseInitialTab(): TabId {
  const rawTab = new URLSearchParams(window.location.search).get("tab");
  return rawTab === "processes" || rawTab === "traffic" ? rawTab : "overview";
}

function DashboardApp({
  session,
  activeTab,
  setActiveTab,
  onOpenSettings,
}: {
  session: MonitorSession;
  activeTab: TabId;
  setActiveTab: (tab: TabId) => void;
  onOpenSettings: () => void;
}) {
  const {
    sidecarAlive,
    snapshot,
    config,
    traffic,
    privilege,
    updateConfig,
    resetTodayTraffic,
    resetAllTraffic,
  } = session;

  const [procQuery, setProcQuery] = useState("");
  const [procSort, setProcSort] = useState<ProcSortKey>("cpu");
  const [confirmResetToday, setConfirmResetToday] = useState(false);
  const [confirmResetAll, setConfirmResetAll] = useState(false);

  useEffect(() => {
    if (!isLukitRuntime()) return;

    const unsubInput = lukit.onInput((value) => {
      const trimmed = value.trim();
      setProcQuery(trimmed);
      if (trimmed.length > 0) {
        setActiveTab("processes");
      }
    });

    lukit.input.setPlaceholder("输入进程名筛选（自动切换至进程排行）…");

    return () => {
      unsubInput();
      lukit.input.setPlaceholder(null);
    };
  }, [setActiveTab]);

  const handleResetToday = useCallback(() => {
    if (!confirmResetToday) {
      setConfirmResetToday(true);
      setConfirmResetAll(false);
      return;
    }
    setConfirmResetToday(false);
    resetTodayTraffic();
  }, [confirmResetToday, resetTodayTraffic]);

  const handleResetAll = useCallback(() => {
    if (!confirmResetAll) {
      setConfirmResetAll(true);
      setConfirmResetToday(false);
      return;
    }
    setConfirmResetAll(false);
    resetAllTraffic();
  }, [confirmResetAll, resetAllTraffic]);

  // 按 activeTab 惰性计算，避免后台 tab 每秒无效排序与数组映射
  const filteredProcesses = useMemo(() => {
    if (activeTab !== "processes" || !snapshot) return [];
    const q = procQuery.toLowerCase();
    const list = snapshot.topProcesses.filter(
      (p) => !q || p.name.toLowerCase().includes(q) || String(p.pid).includes(q)
    );
    return list.sort((a, b) => {
      if (procSort === "memory") return b.memoryBytes - a.memoryBytes;
      if (procSort === "disk") {
        return b.diskReadBps + b.diskWriteBps - (a.diskReadBps + a.diskWriteBps);
      }
      return b.cpuPercent - a.cpuPercent;
    });
  }, [activeTab, snapshot, procQuery, procSort]);

  const overviewSeries = useMemo(() => {
    if (activeTab !== "overview" || !snapshot) {
      return { rx: [], tx: [], cpu: [], mem: [] };
    }
    const len = snapshot.history.length;
    const rx = new Array<number>(len);
    const tx = new Array<number>(len);
    const cpu = new Array<number>(len);
    const mem = new Array<number>(len);
    for (let i = 0; i < len; i++) {
      const h = snapshot.history[i];
      rx[i] = h.rxBps;
      tx[i] = h.txBps;
      cpu[i] = h.cpu;
      mem[i] = h.mem;
    }
    return { rx, tx, cpu, mem };
  }, [activeTab, snapshot]);

  const maxDailyTotal = useMemo(() => {
    if (activeTab !== "traffic" || !traffic) return 1;
    let peak = 1;
    for (const d of traffic.daily) {
      const total = d.rxBytes + d.txBytes;
      if (total > peak) peak = total;
    }
    return peak;
  }, [activeTab, traffic]);

  const interfaceKey = snapshot ? snapshot.interfaces.map((i) => i.name).join("\0") : "";
  const activeInterface = snapshot?.activeInterface ?? "";

  const interfaceOptions = useMemo(() => {
    if (activeTab !== "overview") return [];
    const opts = [
      { value: "all", label: "全部网卡汇总" },
      {
        value: "auto",
        label:
          config.netInterface === "auto" && activeInterface && activeInterface !== "all"
            ? `自动 (${activeInterface})`
            : "自动选最活跃网卡",
      },
    ];
    if (interfaceKey) {
      for (const name of interfaceKey.split("\0")) {
        opts.push({ value: name, label: name });
      }
    }
    return opts;
  }, [activeTab, interfaceKey, activeInterface, config.netInterface]);

  const diskPct =
    snapshot && snapshot.diskTotalBytes > 0
      ? (snapshot.diskUsedBytes / snapshot.diskTotalBytes) * 100
      : 0;

  return (
    <div className="app-shell">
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

        <div className="sidebar-bottom">
          <button
            type="button"
            className="nav-item"
            onClick={onOpenSettings}
          >
            <Settings size={15} />
            <span>偏好设置</span>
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
        </div>
      </aside>

      <main className="content-pane">
        {!snapshot || !traffic ? (
          <div className="fluent-card" style={{ padding: "28px 20px", textAlign: "center" }}>
            <div style={{ fontSize: 13.5, fontWeight: 600, marginBottom: 4 }}>
              正在连接性能监视器原生引擎…
            </div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
              首次采样约需 0.3 秒，完成后自动展示实时指标
            </div>
          </div>
        ) : (
          <>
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
                      values={overviewSeries.rx}
                      secondaryValues={overviewSeries.tx}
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
                      values={overviewSeries.cpu}
                      secondaryValues={overviewSeries.mem}
                      maxVal={100}
                      color="var(--accent)"
                      secondaryColor="var(--amber)"
                      height={92}
                    />
                  </div>
                </div>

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
                      由 Rust Sidecar 本地持久化记录，保留近 35 天每日记录并按自然月汇总
                    </div>
                  </div>
                  <div style={{ display: "flex", gap: 6 }}>
                    {(confirmResetToday || confirmResetAll) && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => {
                          setConfirmResetToday(false);
                          setConfirmResetAll(false);
                        }}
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
                      <span>{confirmResetToday ? "确认清零今日" : "重置今日流量"}</span>
                    </button>
                    <button
                      type="button"
                      className={`btn ${confirmResetAll ? "danger" : ""}`}
                      onClick={handleResetAll}
                    >
                      <RotateCcw size={13} />
                      <span>{confirmResetAll ? "确认清空全部" : "清空全部"}</span>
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
                      <span>本月下载</span>
                      <ArrowDown size={14} style={{ color: "var(--green)" }} />
                    </div>
                    <div className="kpi-value">{formatBytes(traffic.monthRx)}</div>
                    <div className="kpi-sub">自然月累计下行</div>
                  </div>
                  <div className="kpi-card">
                    <div className="kpi-head">
                      <span>本月上传</span>
                      <ArrowUp size={14} style={{ color: "var(--accent)" }} />
                    </div>
                    <div className="kpi-value">{formatBytes(traffic.monthTx)}</div>
                    <div className="kpi-sub">自然月累计上行</div>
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
                  {traffic.daily.length === 0 ? (
                    <div
                      style={{
                        height: 126,
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "center",
                        fontSize: 12,
                        color: "var(--text-tertiary)",
                      }}
                    >
                      暂无历史流量记录
                    </div>
                  ) : (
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
                  )}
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

function resolveRouteTarget(
  route?: string | null,
  params?: Record<string, unknown> | null,
  featureCode?: string | null
): { mode: "dashboard" | "settings"; tab?: TabId } | null {
  const feature = (featureCode || "").trim();
  const cleanRoute = (route || "").replace(/^\/+/, "");
  const tabParam = typeof params?.tab === "string" ? params.tab : "";
  if (feature === "settings" || cleanRoute === "settings" || tabParam === "settings") {
    return { mode: "settings" };
  }
  const candidate = tabParam || cleanRoute;
  if (candidate === "overview" || candidate === "processes" || candidate === "traffic") {
    return { mode: "dashboard", tab: candidate };
  }
  if (feature || tabParam) {
    return { mode: "dashboard" };
  }
  return null;
}

function RootRouter() {
  const [mode, setMode] = useState<"dashboard" | "settings">(() =>
    isSettingsInitial() ? "settings" : "dashboard"
  );
  const [activeTab, setActiveTab] = useState<TabId>(parseInitialTab);
  const session = useMonitorSession(mode === "settings" ? "lite" : "full");

  useEffect(() => {
    if (!isLukitRuntime()) return;

    const applyTarget = (
      route?: string | null,
      params?: Record<string, unknown> | null,
      featureCode?: string | null,
      fallbackDashboard = false
    ) => {
      const target = resolveRouteTarget(route, params, featureCode);
      if (!target) {
        if (fallbackDashboard) setMode("dashboard");
        return;
      }
      setMode(target.mode);
      if (target.tab) {
        setActiveTab(target.tab);
      }
    };

    const unsubEnter = lukit.onEnter((ev) => {
      applyTarget(
        ev.route,
        ev.params as Record<string, unknown> | null | undefined,
        ev.featureCode,
        true
      );
    });

    const unsubRoute = lukit.onRouteChange((ev) => {
      applyTarget(
        ev.route,
        ev.params as Record<string, unknown> | null | undefined,
        null,
        false
      );
    });

    return () => {
      unsubEnter();
      unsubRoute();
    };
  }, []);

  return mode === "settings" ? (
    <SettingsApp session={session} onBack={() => setMode("dashboard")} />
  ) : (
    <DashboardApp
      session={session}
      activeTab={activeTab}
      setActiveTab={setActiveTab}
      onOpenSettings={() => setMode("settings")}
    />
  );
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <RootRouter />
  </React.StrictMode>
);
