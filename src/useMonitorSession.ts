import { useCallback, useEffect, useRef, useState } from "react";
import type {
  AutostartStatus,
  MetricsSnapshot,
  MonitorConfig,
  PrivilegeStatus,
  SubscriptionProfile,
  TickMetricsPayload,
  TrafficHistory,
  TrafficSummary,
} from "./types";
import { DEFAULT_CONFIG } from "./types";
import {
  configsEqual,
  createDemoSnapshot,
  createDemoTraffic,
  ensureMonitorSidecar,
  fetchAutostartStatus,
  fetchPrivilegeStatus,
  isLukitRuntime,
  loadInitialConfig,
  lukit,
  normalizeConfig,
  persistSyncedConfig,
  sendSidecarCommand,
} from "./sdk";

export interface UpdateConfigOptions {
  debounceMs?: number;
}

export interface MonitorSession {
  theme: "dark" | "light";
  sidecarAlive: boolean;
  snapshot: MetricsSnapshot | null;
  config: MonitorConfig;
  traffic: TrafficHistory | null;
  privilege: PrivilegeStatus;
  autostart: AutostartStatus;
  savedNotice: boolean;
  updateConfig: (patch: Partial<MonitorConfig>, options?: UpdateConfigOptions) => void;
  resetTodayTraffic: () => void;
  resetAllTraffic: () => void;
}

function getInitialTheme(): "dark" | "light" {
  const raw = new URLSearchParams(window.location.search).get("theme");
  return raw === "light" ? "light" : "dark";
}

function generateClientId(): string {
  return `ui-${Math.random().toString(36).slice(2, 10)}`;
}

export function useMonitorSession(profile: SubscriptionProfile = "full"): MonitorSession {
  const runtime = isLukitRuntime();
  const [theme, setTheme] = useState<"dark" | "light">(getInitialTheme);
  const sessionIdRef = useRef<string | null>(null);
  const clientIdRef = useRef<string>(generateClientId());
  const profileRef = useRef<SubscriptionProfile>(profile);
  profileRef.current = profile;
  const [sidecarAlive, setSidecarAlive] = useState<boolean>(!runtime);
  const [snapshot, setSnapshot] = useState<MetricsSnapshot | null>(() =>
    runtime ? null : createDemoSnapshot()
  );
  const [config, setConfig] = useState<MonitorConfig>(DEFAULT_CONFIG);
  const configRef = useRef<MonitorConfig>(DEFAULT_CONFIG);
  const [traffic, setTraffic] = useState<TrafficHistory | null>(() =>
    runtime ? null : createDemoTraffic()
  );
  const [privilege, setPrivilege] = useState<PrivilegeStatus>({
    elevated: false,
    platform: "windows",
    canReadHardwareSensors: false,
  });
  const [autostart, setAutostart] = useState<AutostartStatus>({
    declared: true,
    allowed: true,
    enabled: !runtime,
    mode: "sidecar",
    pageId: null,
    delayMs: 1500,
  });
  const [savedNotice, setSavedNotice] = useState(false);

  const savedNoticeTimerRef = useRef<number | null>(null);
  const sendTimerRef = useRef<number | null>(null);
  const syncTimerRef = useRef<number | null>(null);
  const pendingSendRef = useRef<boolean>(false);
  const pendingSyncRef = useRef<boolean>(false);
  const pendingLocalUntilRef = useRef<number>(0);
  const receivedRemoteConfigRef = useRef<boolean>(false);
  const localEditedRef = useRef<boolean>(false);
  const requestedFullAfterTickRef = useRef<boolean>(false);
  const hasLoadedFullStateRef = useRef<boolean>(false);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const applyRemoteConfig = useCallback((rawCfg: Partial<MonitorConfig>) => {
    receivedRemoteConfigRef.current = true;
    // 用户刚在本地拖动滑块或打字时，忽略异步回推的旧配置，防止回跳抖动
    if (Date.now() < pendingLocalUntilRef.current) return;
    const liveCfg = normalizeConfig(rawCfg);
    if (!configsEqual(configRef.current, liveCfg)) {
      configRef.current = liveCfg;
      setConfig(liveCfg);
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    let heartbeatTimer: number | null = null;
    const clientId = clientIdRef.current;

    const init = async () => {
      const [cfg, priv, auto] = await Promise.all([
        loadInitialConfig(),
        fetchPrivilegeStatus(),
        fetchAutostartStatus(),
      ]);
      if (disposed) return;
      // 避免慢返回的 sync.read() 覆盖已收到的 sidecar 实时配置或用户刚做的编辑
      if (
        !receivedRemoteConfigRef.current &&
        !localEditedRef.current &&
        !configsEqual(configRef.current, cfg)
      ) {
        configRef.current = cfg;
        setConfig(cfg);
      }
      setPrivilege(priv);
      setAutostart(auto);

      const sid = await ensureMonitorSidecar();
      if (disposed) return;
      sessionIdRef.current = sid;
      if (sid && runtime) {
        setSidecarAlive(true);
        await sendSidecarCommand(sid, {
          cmd: "subscribe",
          clientId,
          profile: profileRef.current,
        });
        heartbeatTimer = window.setInterval(() => {
          void sendSidecarCommand(sessionIdRef.current, { cmd: "heartbeat", clientId });
        }, 10_000);
      }
    };
    void init();

    if (!runtime) {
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
      if (ev.event === "exit" || ev.event === "restarting") {
        setSidecarAlive(false);
        return;
      }
      if (ev.event === "restarted") {
        setSidecarAlive(true);
        requestedFullAfterTickRef.current = false;
        hasLoadedFullStateRef.current = false;
        void sendSidecarCommand(sessionIdRef.current, {
          cmd: "subscribe",
          clientId,
          profile: profileRef.current,
        });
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
          requestedFullAfterTickRef.current = false;
          hasLoadedFullStateRef.current = true;
          if (msg.snapshot) setSnapshot(msg.snapshot as MetricsSnapshot);
          if (msg.config) applyRemoteConfig(msg.config as Partial<MonitorConfig>);
          if (msg.traffic) setTraffic(msg.traffic as TrafficHistory);
          if (typeof msg.elevated === "boolean") {
            const elev = msg.elevated;
            setPrivilege((prev) => (prev.elevated === elev ? prev : { ...prev, elevated: elev }));
          }
        } else if (msg.type === "monitor:tick") {
          setSidecarAlive(true);
          if (msg.snapshot) {
            const tick = msg.snapshot as TickMetricsPayload;
            const latest = tick.latestPoint;
            setSnapshot((prev) => {
              let nextHistory = prev?.history ?? [];
              if (latest && profileRef.current === "full") {
                const last = nextHistory[nextHistory.length - 1];
                if (!last || last.tsMs !== latest.tsMs) {
                  nextHistory =
                    nextHistory.length >= 60
                      ? [...nextHistory.slice(-59), latest]
                      : [...nextHistory, latest];
                }
              }
              return {
                ...tick,
                cpuBrand: prev?.cpuBrand ?? "",
                history: nextHistory,
              };
            });
          }
          if (msg.trafficSummary) {
            const sum = msg.trafficSummary as TrafficSummary;
            if (
              !hasLoadedFullStateRef.current &&
              !requestedFullAfterTickRef.current &&
              sessionIdRef.current
            ) {
              requestedFullAfterTickRef.current = true;
              void sendSidecarCommand(sessionIdRef.current, { cmd: "get_state" });
            }
            setTraffic((prev) => {
              if (!prev || prev.daily.length === 0) {
                if (
                  prev &&
                  hasLoadedFullStateRef.current &&
                  (sum.todayRx > 0 || sum.todayTx > 0)
                ) {
                  return {
                    ...sum,
                    daily: [
                      {
                        date: sum.todayDate,
                        rxBytes: sum.todayRx,
                        txBytes: sum.todayTx,
                      },
                    ],
                  };
                }
                if (
                  prev &&
                  prev.todayDate === sum.todayDate &&
                  prev.todayRx === sum.todayRx &&
                  prev.todayTx === sum.todayTx &&
                  prev.monthRx === sum.monthRx &&
                  prev.monthTx === sum.monthTx
                ) {
                  return prev;
                }
                return { ...sum, daily: prev?.daily ?? [] };
              }
              const lastIdx = prev.daily.length - 1;
              const last = prev.daily[lastIdx];
              let nextDaily = prev.daily;
              if (last.date === sum.todayDate) {
                if (last.rxBytes !== sum.todayRx || last.txBytes !== sum.todayTx) {
                  nextDaily = prev.daily.slice();
                  nextDaily[lastIdx] = {
                    date: last.date,
                    rxBytes: sum.todayRx,
                    txBytes: sum.todayTx,
                  };
                }
              } else {
                nextDaily = [
                  ...prev.daily.slice(-34),
                  { date: sum.todayDate, rxBytes: sum.todayRx, txBytes: sum.todayTx },
                ];
              }
              if (
                nextDaily === prev.daily &&
                prev.todayDate === sum.todayDate &&
                prev.todayRx === sum.todayRx &&
                prev.todayTx === sum.todayTx &&
                prev.monthRx === sum.monthRx &&
                prev.monthTx === sum.monthTx
              ) {
                return prev;
              }
              return {
                todayDate: sum.todayDate,
                todayRx: sum.todayRx,
                todayTx: sum.todayTx,
                monthRx: sum.monthRx,
                monthTx: sum.monthTx,
                daily: nextDaily,
              };
            });
          }
        } else if (msg.type === "monitor:config") {
          if (msg.config) applyRemoteConfig(msg.config as Partial<MonitorConfig>);
          if (msg.traffic) setTraffic(msg.traffic as TrafficHistory);
        }
      } catch {
        // ignore non-JSON debug output
      }
    });

    return () => {
      disposed = true;
      if (heartbeatTimer !== null) window.clearInterval(heartbeatTimer);
      if (savedNoticeTimerRef.current !== null) window.clearTimeout(savedNoticeTimerRef.current);
      if (sendTimerRef.current !== null) {
        window.clearTimeout(sendTimerRef.current);
        sendTimerRef.current = null;
      }
      if (syncTimerRef.current !== null) {
        window.clearTimeout(syncTimerRef.current);
        syncTimerRef.current = null;
      }
      // 卸载时立即 flush 待发送的防抖修改，避免关闭设置页丢失最后一次调整
      if (pendingSendRef.current && sessionIdRef.current) {
        pendingSendRef.current = false;
        void sendSidecarCommand(sessionIdRef.current, {
          cmd: "set_config",
          config: configRef.current,
        });
      }
      if (pendingSyncRef.current) {
        pendingSyncRef.current = false;
        void persistSyncedConfig(configRef.current);
      }
      if (sessionIdRef.current) {
        void sendSidecarCommand(sessionIdRef.current, { cmd: "unsubscribe", clientId });
      }
      unsubTheme();
      unsubSidecar();
    };
  }, [runtime, applyRemoteConfig]);

  useEffect(() => {
    if (!runtime || !sessionIdRef.current) return;
    void sendSidecarCommand(sessionIdRef.current, {
      cmd: "set_profile",
      clientId: clientIdRef.current,
      profile,
    });
  }, [runtime, profile]);

  const updateConfig = useCallback(
    (patch: Partial<MonitorConfig>, options?: UpdateConfigOptions) => {
      const next = normalizeConfig({ ...configRef.current, ...patch });
      if (configsEqual(configRef.current, next)) return;

      localEditedRef.current = true;
      configRef.current = next;
      setConfig(next);

      const debounceMs = options?.debounceMs ?? 0;
      pendingLocalUntilRef.current = Date.now() + Math.max(400, debounceMs + 350);

      if (sendTimerRef.current !== null) {
        window.clearTimeout(sendTimerRef.current);
        sendTimerRef.current = null;
      }
      if (syncTimerRef.current !== null) {
        window.clearTimeout(syncTimerRef.current);
        syncTimerRef.current = null;
      }

      const dispatchSend = () => {
        pendingSendRef.current = false;
        void sendSidecarCommand(sessionIdRef.current, {
          cmd: "set_config",
          config: configRef.current,
        });
      };
      const dispatchSync = () => {
        pendingSyncRef.current = false;
        void persistSyncedConfig(configRef.current);
      };

      if (debounceMs > 0) {
        pendingSendRef.current = true;
        pendingSyncRef.current = true;
        sendTimerRef.current = window.setTimeout(dispatchSend, debounceMs);
        syncTimerRef.current = window.setTimeout(dispatchSync, Math.max(debounceMs, 400));
      } else {
        dispatchSend();
        pendingSyncRef.current = true;
        syncTimerRef.current = window.setTimeout(dispatchSync, 300);
      }

      setSavedNotice(true);
      if (savedNoticeTimerRef.current !== null) {
        window.clearTimeout(savedNoticeTimerRef.current);
      }
      savedNoticeTimerRef.current = window.setTimeout(() => {
        setSavedNotice(false);
        savedNoticeTimerRef.current = null;
      }, 1400);
    },
    []
  );

  const resetTodayTraffic = useCallback(() => {
    setTraffic((prev) => {
      if (!prev) return prev;
      const nextMonthRx = Math.max(0, prev.monthRx - prev.todayRx);
      const nextMonthTx = Math.max(0, prev.monthTx - prev.todayTx);
      const nextDaily = prev.daily.map((d) =>
        d.date === prev.todayDate ? { ...d, rxBytes: 0, txBytes: 0 } : d
      );
      return {
        ...prev,
        todayRx: 0,
        todayTx: 0,
        monthRx: nextMonthRx,
        monthTx: nextMonthTx,
        daily: nextDaily,
      };
    });
    void sendSidecarCommand(sessionIdRef.current, { cmd: "reset_today_traffic" });
  }, []);

  const resetAllTraffic = useCallback(() => {
    setTraffic((prev) =>
      prev
        ? { ...prev, todayRx: 0, todayTx: 0, monthRx: 0, monthTx: 0, daily: [] }
        : prev
    );
    void sendSidecarCommand(sessionIdRef.current, { cmd: "reset_all_traffic" });
  }, []);

  return {
    theme,
    sidecarAlive,
    snapshot,
    config,
    traffic,
    privilege,
    autostart,
    savedNotice,
    updateConfig,
    resetTodayTraffic,
    resetAllTraffic,
  };
}
