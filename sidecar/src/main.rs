mod config;
mod metrics;
mod platform;
mod protocol;
mod renderer;

use std::io::{self, BufRead};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{
    load_state, resolve_theme_mode, save_state, state_file_path, MonitorConfig, PersistedState,
    RuntimeTheme,
};
use crate::metrics::MetricsCollector;
use crate::platform::{run_native_shell, SharedRenderState, ShellAction};
use crate::protocol::{
    emit_config_updated, emit_state_snapshot, host_open_plugin, host_open_settings,
    host_send_notification, host_sync_tray_menu,
};

struct AppCore {
    state: PersistedState,
    theme: RuntimeTheme,
    elevated: bool,
    reset_net_baseline: bool,
    last_cpu_alert: Option<Instant>,
    last_mem_alert: Option<Instant>,
    last_temp_alert: Option<Instant>,
}

fn cycle_layout_name(current: &str) -> String {
    match current {
        "compact" => "detailed".to_string(),
        "detailed" => "horizontal".to_string(),
        _ => "compact".to_string(),
    }
}

fn apply_action(
    core: &Arc<Mutex<AppCore>>,
    render_state: &Arc<Mutex<SharedRenderState>>,
    state_path: &std::path::Path,
    action: ShellAction,
) {
    match action {
        ShellAction::OpenMain(route) => {
            host_open_plugin(route.as_deref());
            return;
        }
        ShellAction::OpenSettings => {
            host_open_settings();
            return;
        }
        _ => {}
    }

    let updated = {
        let Ok(mut guard) = core.lock() else {
            return;
        };
        match action {
            ShellAction::ToggleFloating => {
                guard.state.config.show_floating = !guard.state.config.show_floating;
            }
            ShellAction::ToggleTaskbar => {
                guard.state.config.show_taskbar = !guard.state.config.show_taskbar;
            }
            ShellAction::ToggleLock => {
                guard.state.config.lock_position = !guard.state.config.lock_position;
            }
            ShellAction::ToggleClickThrough => {
                guard.state.config.click_through = !guard.state.config.click_through;
            }
            ShellAction::ToggleEdgeDockBall => {
                guard.state.config.edge_dock_ball = !guard.state.config.edge_dock_ball;
            }
            ShellAction::CycleLayout => {
                guard.state.config.floating_layout =
                    cycle_layout_name(&guard.state.config.floating_layout);
            }
            ShellAction::ResetTodayTraffic => {
                guard.state.traffic.reset_today();
            }
            ShellAction::SaveFloatingPosition(x, y) => {
                guard.state.config.floating_x = Some(x);
                guard.state.config.floating_y = Some(y);
            }
            ShellAction::SaveTaskbarPosition(x, y) => {
                guard.state.config.taskbar_x = Some(x);
                guard.state.config.taskbar_y = Some(y);
            }
            ShellAction::SetNetInterface(iface) => {
                guard.state.config.net_interface = iface;
            }
            ShellAction::SetTaskbarLayout(layout) => {
                guard.state.config.taskbar_layout = layout;
            }
            ShellAction::OpenMain(_) | ShellAction::OpenSettings => {}
        }
        guard.state.config.sanitize();
        save_state(state_path, &guard.state);
        (guard.state.config.clone(), guard.state.traffic.clone())
    };

    if let Ok(mut rs) = render_state.lock() {
        rs.config = updated.0.clone();
        rs.traffic = updated.1.clone();
        rs.dirty = true;
    }
    emit_config_updated(&updated.0, &updated.1);
}

fn main() {
    let state_path = state_file_path();
    let crash_log_path = state_path
        .parent()
        .map(|p| p.join("sidecar-crash.log"))
        .unwrap_or_else(|| std::path::PathBuf::from("sidecar-crash.log"));
    std::panic::set_hook(Box::new(move |info| {
        let msg = format!("[panic] {info}\n");
        let _ = std::fs::write(&crash_log_path, msg);
    }));
    let persisted = load_state(&state_path);
    let theme = RuntimeTheme::from_env();
    let elevated = std::env::var("LUKIT_ELEVATED")
        .map(|v| v.trim() == "1")
        .unwrap_or(false);

    let init_config = persisted.config.clone();
    let init_traffic = persisted.traffic.clone();
    let shutdown = Arc::new(AtomicBool::new(false));

    let core = Arc::new(Mutex::new(AppCore {
        state: persisted,
        theme: theme.clone(),
        elevated,
        reset_net_baseline: false,
        last_cpu_alert: None,
        last_mem_alert: None,
        last_temp_alert: None,
    }));

    let render_state = Arc::new(Mutex::new(SharedRenderState {
        snapshot: None,
        traffic: init_traffic,
        config: init_config.clone(),
        theme,
        fullscreen: false,
        dirty: false,
    }));

    // 同步初始化 Lukit 托盘快捷子菜单
    host_sync_tray_menu(&init_config);

    // 1. stdin 双向协议监听线程（lukit:shutdown / lukit:host-event / 前端指令）
    {
        let core_c = Arc::clone(&core);
        let rs_c = Arc::clone(&render_state);
        let shutdown_c = Arc::clone(&shutdown);
        let path_c = state_path.clone();

        std::thread::Builder::new()
            .name("monitor-stdin".into())
            .spawn(move || {
                let stdin = io::stdin();
                for line in stdin.lock().lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };

                    if let Some(msg_type) = val.get("type").and_then(|v| v.as_str()) {
                        match msg_type {
                            "lukit:shutdown" => {
                                shutdown_c.store(true, Ordering::Release);
                                break;
                            }
                            "lukit:host-event" => {
                                let ev_name = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
                                let payload = val.get("payload").cloned().unwrap_or(Value::Null);
                                match ev_name {
                                    "theme-changed" => {
                                        let next_mode = payload
                                            .get("resolvedTheme")
                                            .or_else(|| payload.get("theme"))
                                            .and_then(|v| v.as_str())
                                            .map(resolve_theme_mode);
                                        let next_mat = payload
                                            .get("material")
                                            .and_then(|v| v.as_str())
                                            .map(str::to_string);
                                        let next_accent = payload
                                            .get("accent")
                                            .and_then(|v| v.as_str())
                                            .map(str::to_string);
                                        if let Ok(mut g) = core_c.lock() {
                                            if let Some(m) = next_mode {
                                                g.theme.mode = m;
                                            }
                                            if let Some(mat) = next_mat {
                                                g.theme.material = mat;
                                            }
                                            if let Some(acc) = next_accent {
                                                if acc.starts_with('#') {
                                                    g.theme.accent = acc;
                                                }
                                            }
                                            if let Ok(mut rs) = rs_c.lock() {
                                                rs.theme = g.theme.clone();
                                                rs.dirty = true;
                                            }
                                        }
                                    }
                                    "power-event" => {
                                        let pev = payload.get("event").and_then(|v| v.as_str()).unwrap_or("");
                                        if pev == "resume" {
                                            if let Ok(mut g) = core_c.lock() {
                                                g.reset_net_baseline = true;
                                            }
                                        }
                                    }
                                    "display-changed" => {
                                        if let Ok(mut rs) = rs_c.lock() {
                                            rs.dirty = true;
                                        }
                                    }
                                    "fullscreen-changed" => {
                                        let fs = payload
                                            .get("fullscreen")
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(false);
                                        if let Ok(mut rs) = rs_c.lock() {
                                            rs.fullscreen = fs;
                                            rs.dirty = true;
                                        }
                                    }
                                    "tray-menu-click" => {
                                        let item_id =
                                            payload.get("itemId").and_then(|v| v.as_str()).unwrap_or("");
                                        let act = match item_id {
                                            "open-main" => Some(ShellAction::OpenMain(Some("/overview".to_string()))),
                                            "open-settings" => Some(ShellAction::OpenSettings),
                                            "toggle-floating" => Some(ShellAction::ToggleFloating),
                                            "toggle-taskbar" => Some(ShellAction::ToggleTaskbar),
                                            "toggle-lock" => Some(ShellAction::ToggleLock),
                                            "toggle-click-through" => Some(ShellAction::ToggleClickThrough),
                                            "cycle-layout" => Some(ShellAction::CycleLayout),
                                            "reset-today" => Some(ShellAction::ResetTodayTraffic),
                                            _ => None,
                                        };
                                        if let Some(a) = act {
                                            apply_action(&core_c, &rs_c, &path_c, a);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            "lukit:host-reply" => {}
                            _ => {}
                        }
                        continue;
                    }

                    // 前端主面板 / 设置页发来的业务指令
                    if let Some(cmd) = val.get("cmd").and_then(|v| v.as_str()) {
                        match cmd {
                            "set_config" => {
                                if let Some(cfg_val) = val.get("config") {
                                    if let Ok(mut next_cfg) =
                                        serde_json::from_value::<MonitorConfig>(cfg_val.clone())
                                    {
                                        next_cfg.sanitize();
                                        let updated = if let Ok(mut g) = core_c.lock() {
                                            g.state.config = next_cfg.clone();
                                            save_state(&path_c, &g.state);
                                            Some((g.state.config.clone(), g.state.traffic.clone()))
                                        } else {
                                            None
                                        };
                                        if let Some((cfg, traffic)) = updated {
                                            if let Ok(mut rs) = rs_c.lock() {
                                                rs.config = cfg.clone();
                                                rs.dirty = true;
                                            }
                                            emit_config_updated(&cfg, &traffic);
                                        }
                                    }
                                }
                            }
                            "open_main" => {
                                host_open_plugin(Some("/overview"));
                            }
                            "open_settings" => {
                                host_open_settings();
                            }
                            "reset_today_traffic" => {
                                apply_action(&core_c, &rs_c, &path_c, ShellAction::ResetTodayTraffic);
                            }
                            "reset_all_traffic" => {
                                let updated = if let Ok(mut g) = core_c.lock() {
                                    g.state.traffic.reset_all();
                                    save_state(&path_c, &g.state);
                                    Some((g.state.config.clone(), g.state.traffic.clone()))
                                } else {
                                    None
                                };
                                if let Some((cfg, traffic)) = updated {
                                    emit_config_updated(&cfg, &traffic);
                                }
                            }
                            "get_state" => {
                                let maybe_snap = rs_c.lock().ok().and_then(|r| r.snapshot.clone());
                                if let (Some(snap), Ok(g)) = (maybe_snap, core_c.lock()) {
                                    emit_state_snapshot(
                                        &snap,
                                        &g.state.config,
                                        &g.state.traffic,
                                        &g.theme,
                                        g.elevated,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                // stdin EOF：宿主已关闭管道，优雅退出
                shutdown_c.store(true, Ordering::Release);
            })
            .ok();
    }

    // 2. 系统指标采集、流量累计与阈值告警线程
    {
        let core_c = Arc::clone(&core);
        let rs_c = Arc::clone(&render_state);
        let shutdown_c = Arc::clone(&shutdown);
        let path_c = state_path.clone();

        std::thread::Builder::new()
            .name("monitor-collector".into())
            .spawn(move || {
                let mut collector = MetricsCollector::new();
                let mut ticks_since_save: u32 = 0;

                while !shutdown_c.load(Ordering::Acquire) {
                    let (iface, refresh_ms, need_reset) = {
                        if let Ok(mut g) = core_c.lock() {
                            let r = g.reset_net_baseline;
                            g.reset_net_baseline = false;
                            (
                                g.state.config.net_interface.clone(),
                                g.state.config.refresh_ms,
                                r,
                            )
                        } else {
                            ("all".to_string(), 1000, false)
                        }
                    };

                    if need_reset {
                        collector.reset_baselines();
                    }

                    let (snap, rx_d, tx_d) = collector.sample(&iface);

                    let payload_pack = {
                        if let Ok(mut g) = core_c.lock() {
                            g.state.traffic.record_delta(rx_d, tx_d);
                            ticks_since_save += 1;
                            if ticks_since_save >= 30 {
                                ticks_since_save = 0;
                                save_state(&path_c, &g.state);
                            }

                            // 阈值告警（每类 60s 冷却防刷屏）
                            if g.state.config.alert_enabled {
                                let now = Instant::now();
                                let cooldown = Duration::from_secs(60);
                                if snap.cpu_usage >= g.state.config.cpu_alert_threshold
                                    && g.last_cpu_alert
                                        .map(|t| now.duration_since(t) >= cooldown)
                                        .unwrap_or(true)
                                {
                                    g.last_cpu_alert = Some(now);
                                    host_send_notification(
                                        "CPU 占用过高",
                                        &format!(
                                            "当前 CPU 占用 {:.1}%，已超过告警阈值 {:.0}%",
                                            snap.cpu_usage, g.state.config.cpu_alert_threshold
                                        ),
                                        "warning",
                                        "monitor-cpu",
                                    );
                                }
                                if snap.mem_usage >= g.state.config.mem_alert_threshold
                                    && g.last_mem_alert
                                        .map(|t| now.duration_since(t) >= cooldown)
                                        .unwrap_or(true)
                                {
                                    g.last_mem_alert = Some(now);
                                    host_send_notification(
                                        "内存占用过高",
                                        &format!(
                                            "当前内存占用 {:.1}%，已超过告警阈值 {:.0}%",
                                            snap.mem_usage, g.state.config.mem_alert_threshold
                                        ),
                                        "warning",
                                        "monitor-mem",
                                    );
                                }
                                if let Some(temp) = snap.cpu_temp_c {
                                    if temp >= g.state.config.temp_alert_threshold
                                        && g.last_temp_alert
                                            .map(|t| now.duration_since(t) >= cooldown)
                                            .unwrap_or(true)
                                    {
                                        g.last_temp_alert = Some(now);
                                        host_send_notification(
                                            "硬件温度过高",
                                            &format!(
                                                "当前处理器温度 {:.1}°C，已超过告警阈值 {:.0}°C",
                                                temp, g.state.config.temp_alert_threshold
                                            ),
                                            "error",
                                            "monitor-temp",
                                        );
                                    }
                                }
                            }

                            Some((
                                g.state.config.clone(),
                                g.state.traffic.clone(),
                                g.theme.clone(),
                                g.elevated,
                            ))
                        } else {
                            None
                        }
                    };

                    if let Ok(mut rs) = rs_c.lock() {
                        rs.snapshot = Some(snap.clone());
                        if let Some((_, ref traffic, _, _)) = payload_pack {
                            rs.traffic = traffic.clone();
                        }
                        rs.dirty = true;
                    }

                    if let Some((cfg, traffic, theme, elev)) = payload_pack {
                        emit_state_snapshot(&snap, &cfg, &traffic, &theme, elev);
                    }

                    // 分片睡眠确保收到 shutdown 后 50ms 内快速退出
                    let sleep_total = refresh_ms.clamp(500, 5000);
                    let mut slept = 0u64;
                    while slept < sleep_total && !shutdown_c.load(Ordering::Acquire) {
                        let step = (sleep_total - slept).min(50);
                        std::thread::sleep(Duration::from_millis(step));
                        slept += step;
                    }
                }
            })
            .ok();
    }

    // 3. 主线程运行平台原生零 WebView 渲染外壳
    let core_act = Arc::clone(&core);
    let rs_act = Arc::clone(&render_state);
    let path_act = state_path.clone();
    let on_action = Arc::new(move |act: ShellAction| {
        apply_action(&core_act, &rs_act, &path_act, act);
    });

    run_native_shell(Arc::clone(&render_state), Arc::clone(&shutdown), on_action);

    // 4. 优雅退出落盘：确保今日与本月流量统计零丢失
    if let Ok(g) = core.lock() {
        save_state(&state_path, &g.state);
    };
}
