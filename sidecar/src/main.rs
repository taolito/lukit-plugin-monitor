mod config;
mod metrics;
mod platform;
mod protocol;
mod renderer;

use std::collections::HashMap;
use std::io::{self, BufRead};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{
    load_state, resolve_theme_mode, save_state, state_file_path, MonitorConfig, PersistedState,
    RuntimeTheme, TrafficSummary,
};
use crate::metrics::{MetricsCollector, SampleOptions};
use crate::platform::{run_native_shell, wake_native_shell, SharedRenderState, ShellAction};
use crate::protocol::{
    emit_config_updated, emit_state_snapshot, emit_tick_snapshot, host_open_plugin,
    host_open_settings, host_send_notification, host_sync_tray_menu,
};

const SUBSCRIPTION_TTL: Duration = Duration::from_secs(30);
const SAVE_DEBOUNCE: Duration = Duration::from_millis(300);
const TRAFFIC_SAVE_INTERVAL: Duration = Duration::from_secs(30);

struct PendingAlert {
    title: &'static str,
    body: String,
    level: &'static str,
    tag: &'static str,
}

struct SubscriberState {
    last_seen: Instant,
    needs_full: bool,
    full_profile: bool,
}

struct AppCore {
    state: PersistedState,
    theme: RuntimeTheme,
    elevated: bool,
    reset_net_baseline: bool,
    force_sample: bool,
    last_cpu_alert: Option<Instant>,
    last_mem_alert: Option<Instant>,
    last_temp_alert: Option<Instant>,
    subscribers: HashMap<String, SubscriberState>,
    save_dirty: bool,
    urgent_save_since: Option<Instant>,
    last_saved_at: Instant,
}

impl AppCore {
    fn mark_config_dirty(&mut self) {
        self.save_dirty = true;
        if self.urgent_save_since.is_none() {
            self.urgent_save_since = Some(Instant::now());
        }
    }

    fn has_active_subscribers(&mut self, now: Instant) -> bool {
        self.subscribers
            .retain(|_, sub| now.duration_since(sub.last_seen) < SUBSCRIPTION_TTL);
        !self.subscribers.is_empty()
    }

    fn has_full_subscribers(&self) -> bool {
        self.subscribers.values().any(|sub| sub.full_profile)
    }

    fn has_pending_full_snapshot(&self) -> bool {
        self.subscribers.values().any(|sub| sub.needs_full)
    }

    fn traffic_summary_tuple(&self) -> (u64, u64, u64, u64) {
        (
            self.state.traffic.today_rx,
            self.state.traffic.today_tx,
            self.state.traffic.month_rx,
            self.state.traffic.month_tx,
        )
    }
}

struct WakeSignal {
    mu: Mutex<bool>,
    cv: Condvar,
}

impl WakeSignal {
    fn new() -> Self {
        Self {
            mu: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn notify(&self) {
        if let Ok(mut flagged) = self.mu.lock() {
            *flagged = true;
        }
        self.cv.notify_all();
    }

    fn wait_timeout(&self, dur: Duration) {
        let Ok(mut guard) = self.mu.lock() else {
            return;
        };
        if *guard {
            *guard = false;
            return;
        }
        if let Ok((mut after, _)) = self.cv.wait_timeout(guard, dur) {
            *after = false;
        }
    }
}

fn cycle_layout_name(current: &str) -> String {
    match current {
        "compact" => "detailed".to_string(),
        "detailed" => "horizontal".to_string(),
        _ => "compact".to_string(),
    }
}

fn config_dirty_flags(old: &MonitorConfig, new: &MonitorConfig) -> (bool, bool, bool) {
    let common_hover = old.speed_unit != new.speed_unit
        || old.net_interface != new.net_interface
        || old.hide_on_fullscreen != new.hide_on_fullscreen
        || old.cpu_alert_threshold != new.cpu_alert_threshold
        || old.mem_alert_threshold != new.mem_alert_threshold
        || old.temp_alert_threshold != new.temp_alert_threshold;
    let common_slots = common_hover
        || old.display_slots != new.display_slots
        || old.metric_labels != new.metric_labels;
    let float_d = common_slots
        || old.show_floating != new.show_floating
        || old.always_on_top != new.always_on_top
        || old.edge_dock_ball != new.edge_dock_ball
        || old.floating_layout != new.floating_layout
        || old.opacity != new.opacity
        || old.click_through != new.click_through
        || old.lock_position != new.lock_position
        || old.floating_x != new.floating_x
        || old.floating_y != new.floating_y
        || old.show_tray_icon != new.show_tray_icon;
    let tb_d = common_slots
        || old.show_taskbar != new.show_taskbar
        || old.taskbar_layout != new.taskbar_layout
        || old.taskbar_monitor != new.taskbar_monitor
        || old.taskbar_position != new.taskbar_position
        || old.taskbar_offset_x != new.taskbar_offset_x
        || old.taskbar_x != new.taskbar_x
        || old.taskbar_y != new.taskbar_y
        || old.taskbar_bg_mode != new.taskbar_bg_mode
        || old.taskbar_bg_color != new.taskbar_bg_color
        || old.taskbar_bg_opacity != new.taskbar_bg_opacity;
    let hover_d = common_hover || old.show_taskbar != new.show_taskbar;
    (float_d, tb_d, hover_d)
}

fn push_render_update(
    render_state: &Arc<Mutex<SharedRenderState>>,
    cfg: MonitorConfig,
    traffic_summary: Option<(u64, u64, u64, u64)>,
    float_dirty: bool,
    taskbar_dirty: bool,
    hover_dirty: bool,
) {
    if let Ok(mut rs) = render_state.lock() {
        rs.config = cfg;
        if let Some(ts) = traffic_summary {
            rs.traffic_summary = ts;
        }
        rs.float_dirty |= float_dirty;
        rs.taskbar_dirty |= taskbar_dirty;
        rs.hover_dirty |= hover_dirty;
    }
    wake_native_shell();
}

fn apply_action(
    core: &Arc<Mutex<AppCore>>,
    render_state: &Arc<Mutex<SharedRenderState>>,
    wake: &Arc<WakeSignal>,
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
        ShellAction::HoverOpened => {
            if let Ok(mut g) = core.lock() {
                g.force_sample = true;
            }
            wake.notify();
            return;
        }
        _ => {}
    }

    let (cfg, traffic_opt, traffic_summary_opt, has_subs, float_d, tb_d, hover_d) = {
        let Ok(mut guard) = core.lock() else {
            return;
        };
        let mut traffic_changed = false;
        let mut float_d = true;
        let mut tb_d = true;
        let mut hover_d = true;

        match action {
            ShellAction::ToggleFloating => {
                guard.state.config.show_floating = !guard.state.config.show_floating;
                if guard.state.config.show_floating {
                    guard.force_sample = true;
                }
                tb_d = false;
                hover_d = false;
            }
            ShellAction::ToggleTaskbar => {
                guard.state.config.show_taskbar = !guard.state.config.show_taskbar;
                if guard.state.config.show_taskbar {
                    guard.force_sample = true;
                }
                float_d = false;
            }
            ShellAction::ToggleLock => {
                guard.state.config.lock_position = !guard.state.config.lock_position;
                tb_d = false;
                hover_d = false;
            }
            ShellAction::ToggleClickThrough => {
                guard.state.config.click_through = !guard.state.config.click_through;
                tb_d = false;
                hover_d = false;
            }
            ShellAction::ToggleEdgeDockBall => {
                guard.state.config.edge_dock_ball = !guard.state.config.edge_dock_ball;
                tb_d = false;
                hover_d = false;
            }
            ShellAction::CycleLayout => {
                guard.state.config.floating_layout =
                    cycle_layout_name(&guard.state.config.floating_layout);
                if guard.state.config.floating_layout == "detailed" {
                    guard.force_sample = true;
                }
                tb_d = false;
                hover_d = false;
            }
            ShellAction::ResetTodayTraffic => {
                guard.state.traffic.reset_today();
                traffic_changed = true;
                float_d = false;
                tb_d = false;
            }
            ShellAction::ResetAllTraffic => {
                guard.state.traffic.reset_all();
                traffic_changed = true;
                float_d = false;
                tb_d = false;
            }
            ShellAction::SaveFloatingPosition(x, y) => {
                if guard.state.config.floating_x == Some(x)
                    && guard.state.config.floating_y == Some(y)
                {
                    return;
                }
                guard.state.config.floating_x = Some(x);
                guard.state.config.floating_y = Some(y);
                // 位置已由原生窗口层直接应用，无需触发下一帧额外重绘
                float_d = false;
                tb_d = false;
                hover_d = false;
            }
            ShellAction::SaveTaskbarPosition(x, y) => {
                if guard.state.config.taskbar_x == Some(x)
                    && guard.state.config.taskbar_y == Some(y)
                {
                    return;
                }
                guard.state.config.taskbar_x = Some(x);
                guard.state.config.taskbar_y = Some(y);
                float_d = false;
                tb_d = false;
                hover_d = false;
            }
            ShellAction::SetNetInterface(iface) => {
                if guard.state.config.net_interface == iface {
                    return;
                }
                guard.state.config.net_interface = iface;
                guard.force_sample = true;
            }
            ShellAction::SetTaskbarLayout(layout) => {
                if guard.state.config.taskbar_layout == layout {
                    return;
                }
                guard.state.config.taskbar_layout = layout;
                float_d = false;
            }
            ShellAction::OpenMain(_) | ShellAction::OpenSettings | ShellAction::HoverOpened => {}
        }
        guard.state.config.sanitize();
        guard.mark_config_dirty();
        let has_subs = guard.has_active_subscribers(Instant::now());
        let traffic_opt = if traffic_changed && has_subs {
            Some(guard.state.traffic.clone())
        } else {
            None
        };
        let ts_opt = if traffic_changed {
            Some(guard.traffic_summary_tuple())
        } else {
            None
        };
        (
            guard.state.config.clone(),
            traffic_opt,
            ts_opt,
            has_subs,
            float_d,
            tb_d,
            hover_d,
        )
    };

    if float_d || tb_d || hover_d || traffic_summary_opt.is_some() {
        push_render_update(
            render_state,
            cfg.clone(),
            traffic_summary_opt,
            float_d,
            tb_d,
            hover_d,
        );
    } else if let Ok(mut rs) = render_state.lock() {
        rs.config = cfg.clone();
    }
    wake.notify();
    if has_subs {
        emit_config_updated(&cfg, traffic_opt.as_ref());
    }
}

fn client_id_from(val: &Value) -> String {
    val.get("clientId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string()
}

fn is_full_profile(val: &Value) -> bool {
    !matches!(val.get("profile").and_then(|v| v.as_str()), Some("lite"))
}

fn emit_full_state(
    core: &Arc<Mutex<AppCore>>,
    render_state: &Arc<Mutex<SharedRenderState>>,
) -> bool {
    let maybe_pack = render_state
        .lock()
        .ok()
        .and_then(|r| r.snapshot.clone().map(|s| (s, r.cpu_brand.clone())));
    let Some((snap, cpu_brand)) = maybe_pack else {
        return false;
    };
    let pack = core.lock().ok().map(|g| {
        (
            g.state.config.clone(),
            g.state.traffic.clone(),
            g.theme.clone(),
            g.elevated,
        )
    });
    if let Some((cfg, traffic, theme, elevated)) = pack {
        emit_state_snapshot(&snap, &cpu_brand, &cfg, &traffic, &theme, elevated);
        return true;
    }
    false
}

fn main() {
    let state_path = state_file_path();
    let crash_log_path = state_path
        .parent()
        .map(|p| p.join("sidecar-crash.log"))
        .unwrap_or_else(|| std::path::PathBuf::from("sidecar-crash.log"));
    std::panic::set_hook(Box::new(move |info| {
        if let Some(parent) = crash_log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let msg = format!("[panic] {info}\n");
        let _ = std::fs::write(&crash_log_path, msg);
    }));
    let persisted = load_state(&state_path);
    let theme = RuntimeTheme::from_env();
    let elevated = std::env::var("LUKIT_ELEVATED")
        .map(|v| v.trim() == "1")
        .unwrap_or(false);

    let init_config = persisted.config.clone();
    let init_ts = (
        persisted.traffic.today_rx,
        persisted.traffic.today_tx,
        persisted.traffic.month_rx,
        persisted.traffic.month_tx,
    );
    let shutdown = Arc::new(AtomicBool::new(false));
    let collector_wake = Arc::new(WakeSignal::new());
    let hover_visible_flag = Arc::new(AtomicBool::new(false));
    let floating_docked_flag = Arc::new(AtomicBool::new(false));
    let fullscreen_flag = Arc::new(AtomicBool::new(false));

    let core = Arc::new(Mutex::new(AppCore {
        state: persisted,
        theme: theme.clone(),
        elevated,
        reset_net_baseline: false,
        force_sample: false,
        last_cpu_alert: None,
        last_mem_alert: None,
        last_temp_alert: None,
        subscribers: HashMap::new(),
        save_dirty: false,
        urgent_save_since: None,
        last_saved_at: Instant::now(),
    }));

    let render_state = Arc::new(Mutex::new(SharedRenderState {
        snapshot: None,
        interfaces_snap: None,
        cpu_brand: String::new(),
        traffic_summary: init_ts,
        config: init_config.clone(),
        theme,
        fullscreen: false,
        float_dirty: false,
        taskbar_dirty: false,
        hover_dirty: false,
        force_reposition: false,
        hover_visible: Arc::clone(&hover_visible_flag),
        floating_docked: Arc::clone(&floating_docked_flag),
        fullscreen_flag: Arc::clone(&fullscreen_flag),
    }));

    host_sync_tray_menu();

    // 1. stdin 双向协议监听线程
    {
        let core_c = Arc::clone(&core);
        let rs_c = Arc::clone(&render_state);
        let shutdown_c = Arc::clone(&shutdown);
        let wake_c = Arc::clone(&collector_wake);

        std::thread::Builder::new()
            .name("monitor-stdin".into())
            .spawn(move || {
                let stdin = io::stdin();
                for line in stdin.lock().lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(mut val) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };

                    if let Some(msg_type) = val.get("type").and_then(|v| v.as_str()) {
                        match msg_type {
                            "lukit:shutdown" => {
                                shutdown_c.store(true, Ordering::Release);
                                wake_c.notify();
                                wake_native_shell();
                                break;
                            }
                            "lukit:host-event" => {
                                let ev_name =
                                    val.get("event").and_then(|v| v.as_str()).unwrap_or("");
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
                                        let updated_theme = core_c.lock().ok().and_then(|mut g| {
                                            let mut visual_changed = false;
                                            if let Some(m) = next_mode {
                                                if g.theme.mode != m {
                                                    g.theme.mode = m;
                                                    visual_changed = true;
                                                }
                                            }
                                            if let Some(mat) = next_mat {
                                                if g.theme.material != mat {
                                                    g.theme.material = mat;
                                                }
                                            }
                                            if let Some(acc) = next_accent {
                                                if crate::config::is_valid_hex_color(&acc)
                                                    && !g.theme.accent.eq_ignore_ascii_case(&acc)
                                                {
                                                    g.theme.accent = acc;
                                                    visual_changed = true;
                                                }
                                            }
                                            if visual_changed {
                                                Some(g.theme.clone())
                                            } else {
                                                None
                                            }
                                        });
                                        if let Some(t) = updated_theme {
                                            if let Ok(mut rs) = rs_c.lock() {
                                                rs.theme = t;
                                                rs.mark_all_dirty();
                                            }
                                            wake_native_shell();
                                        }
                                    }
                                    "power-event" => {
                                        let pev = payload
                                            .get("event")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        if pev == "resume" {
                                            if let Ok(mut g) = core_c.lock() {
                                                g.reset_net_baseline = true;
                                            }
                                            wake_c.notify();
                                        }
                                    }
                                    "display-changed" => {
                                        if let Ok(mut rs) = rs_c.lock() {
                                            rs.force_reposition = true;
                                            rs.mark_all_dirty();
                                        }
                                        wake_native_shell();
                                    }
                                    "fullscreen-changed" => {
                                        let fs = payload
                                            .get("fullscreen")
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(false);
                                        let changed = rs_c
                                            .lock()
                                            .ok()
                                            .map(|mut rs| {
                                                if rs.fullscreen == fs {
                                                    false
                                                } else {
                                                    rs.fullscreen = fs;
                                                    rs.fullscreen_flag
                                                        .store(fs, Ordering::Release);
                                                    rs.mark_all_dirty();
                                                    true
                                                }
                                            })
                                            .unwrap_or(false);
                                        if changed {
                                            if !fs {
                                                if let Ok(mut g) = core_c.lock() {
                                                    g.force_sample = true;
                                                }
                                                wake_c.notify();
                                            }
                                            wake_native_shell();
                                        }
                                    }
                                    "tray-menu-click" => {
                                        let item_id = payload
                                            .get("itemId")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        let act = match item_id {
                                            "open-main" => Some(ShellAction::OpenMain(Some(
                                                "/overview".to_string(),
                                            ))),
                                            "open-settings" => Some(ShellAction::OpenSettings),
                                            "toggle-floating" => Some(ShellAction::ToggleFloating),
                                            "toggle-taskbar" => Some(ShellAction::ToggleTaskbar),
                                            "toggle-lock" => Some(ShellAction::ToggleLock),
                                            "toggle-click-through" => {
                                                Some(ShellAction::ToggleClickThrough)
                                            }
                                            "cycle-layout" => Some(ShellAction::CycleLayout),
                                            "reset-today" => Some(ShellAction::ResetTodayTraffic),
                                            _ => None,
                                        };
                                        if let Some(a) = act {
                                            apply_action(&core_c, &rs_c, &wake_c, a);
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

                    if let Some(cmd) = val.get("cmd").and_then(|v| v.as_str()) {
                        match cmd {
                            "subscribe" => {
                                let cid = client_id_from(&val);
                                let full_profile = is_full_profile(&val);
                                let maybe_snap = rs_c.lock().ok().and_then(|r| {
                                    r.snapshot.clone().map(|s| (s, r.cpu_brand.clone()))
                                });
                                let (full_pack, need_wake) = core_c
                                    .lock()
                                    .ok()
                                    .map(|mut g| {
                                        let now = Instant::now();
                                        let was_active = g.has_active_subscribers(now);
                                        let was_full = g.has_full_subscribers();
                                        let can_send_now = maybe_snap
                                            .as_ref()
                                            .map(|(s, _)| !full_profile || !s.history.is_empty())
                                            .unwrap_or(false);
                                        let pack = if can_send_now {
                                            maybe_snap.as_ref().map(|(snap, brand)| {
                                                (
                                                    Arc::clone(snap),
                                                    brand.clone(),
                                                    g.state.config.clone(),
                                                    g.state.traffic.clone(),
                                                    g.theme.clone(),
                                                    g.elevated,
                                                )
                                            })
                                        } else {
                                            None
                                        };
                                        let sent = pack.is_some();
                                        g.subscribers.insert(
                                            cid,
                                            SubscriberState {
                                                last_seen: now,
                                                needs_full: !sent,
                                                full_profile,
                                            },
                                        );
                                        let wake_needed =
                                            !was_active || (full_profile && !was_full) || !sent;
                                        if wake_needed {
                                            g.force_sample = true;
                                        }
                                        (pack, wake_needed)
                                    })
                                    .unwrap_or((None, false));
                                if let Some((snap, brand, cfg, traffic, theme, elevated)) =
                                    full_pack
                                {
                                    emit_state_snapshot(
                                        &snap, &brand, &cfg, &traffic, &theme, elevated,
                                    );
                                }
                                if need_wake {
                                    wake_c.notify();
                                }
                            }
                            "set_profile" => {
                                let cid = client_id_from(&val);
                                let full_profile = is_full_profile(&val);
                                let need_wake = core_c
                                    .lock()
                                    .ok()
                                    .map(|mut g| {
                                        let now = Instant::now();
                                        let entry = g.subscribers.entry(cid).or_insert_with(|| {
                                            SubscriberState {
                                                last_seen: now,
                                                needs_full: true,
                                                full_profile: false,
                                            }
                                        });
                                        let prev_full = entry.full_profile;
                                        entry.last_seen = now;
                                        entry.full_profile = full_profile;
                                        if full_profile && !prev_full {
                                            entry.needs_full = true;
                                            g.force_sample = true;
                                            true
                                        } else {
                                            false
                                        }
                                    })
                                    .unwrap_or(false);
                                if need_wake {
                                    wake_c.notify();
                                }
                            }
                            "heartbeat" => {
                                let cid = client_id_from(&val);
                                if let Ok(mut g) = core_c.lock() {
                                    let now = Instant::now();
                                    let entry = g.subscribers.entry(cid).or_insert_with(|| {
                                        SubscriberState {
                                            last_seen: now,
                                            needs_full: true,
                                            full_profile: true,
                                        }
                                    });
                                    entry.last_seen = now;
                                }
                            }
                            "unsubscribe" => {
                                let cid = client_id_from(&val);
                                if let Ok(mut g) = core_c.lock() {
                                    g.subscribers.remove(&cid);
                                }
                            }
                            "set_config" => {
                                if let Some(cfg_val) = val.get_mut("config").map(Value::take) {
                                    if let Ok(mut next_cfg) =
                                        serde_json::from_value::<MonitorConfig>(cfg_val)
                                    {
                                        next_cfg.sanitize();
                                        let updated = core_c.lock().ok().map(|mut g| {
                                            let changed = g.state.config != next_cfg;
                                            let dirty = if changed {
                                                let resample = g.state.config.floating_layout
                                                    != next_cfg.floating_layout
                                                    || g.state.config.edge_dock_ball
                                                        != next_cfg.edge_dock_ball
                                                    || g.state.config.hide_on_fullscreen
                                                        != next_cfg.hide_on_fullscreen
                                                    || g.state.config.display_slots
                                                        != next_cfg.display_slots
                                                    || g.state.config.net_interface
                                                        != next_cfg.net_interface
                                                    || g.state.config.show_floating
                                                        != next_cfg.show_floating
                                                    || g.state.config.show_taskbar
                                                        != next_cfg.show_taskbar
                                                    || g.state.config.show_tray_icon
                                                        != next_cfg.show_tray_icon
                                                    || g.state.config.refresh_ms
                                                        != next_cfg.refresh_ms
                                                    || g.state.config.alert_enabled
                                                        != next_cfg.alert_enabled;
                                                let d = config_dirty_flags(&g.state.config, &next_cfg);
                                                g.state.config = next_cfg;
                                                g.mark_config_dirty();
                                                if resample {
                                                    g.force_sample = true;
                                                }
                                                d
                                            } else {
                                                (false, false, false)
                                            };
                                            let has_subs = g.has_active_subscribers(Instant::now());
                                            (g.state.config.clone(), changed, has_subs, dirty)
                                        });
                                        if let Some((cfg, changed, has_subs, (fd, td, hd))) = updated {
                                            if changed {
                                                if fd || td || hd {
                                                    push_render_update(
                                                        &rs_c,
                                                        cfg.clone(),
                                                        None,
                                                        fd,
                                                        td,
                                                        hd,
                                                    );
                                                } else if let Ok(mut rs) = rs_c.lock() {
                                                    rs.config = cfg.clone();
                                                }
                                                wake_c.notify();
                                                if has_subs {
                                                    emit_config_updated(&cfg, None);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            "open_main" => host_open_plugin(Some("/overview")),
                            "open_settings" => host_open_settings(),
                            "reset_today_traffic" => {
                                apply_action(
                                    &core_c,
                                    &rs_c,
                                    &wake_c,
                                    ShellAction::ResetTodayTraffic,
                                );
                            }
                            "reset_all_traffic" => {
                                apply_action(
                                    &core_c,
                                    &rs_c,
                                    &wake_c,
                                    ShellAction::ResetAllTraffic,
                                );
                            }
                            "get_state" => {
                                let sent = emit_full_state(&core_c, &rs_c);
                                if !sent {
                                    if let Ok(mut g) = core_c.lock() {
                                        g.force_sample = true;
                                    }
                                    wake_c.notify();
                                }
                            }
                            _ => {}
                        }
                    }
                }
                shutdown_c.store(true, Ordering::Release);
                wake_c.notify();
                wake_native_shell();
            })
            .ok();
    }

    // 2. 系统指标采集、流量累计、阈值告警与锁外节流持久化线程
    {
        let core_c = Arc::clone(&core);
        let rs_c = Arc::clone(&render_state);
        let shutdown_c = Arc::clone(&shutdown);
        let wake_c = Arc::clone(&collector_wake);
        let hover_vis_c = Arc::clone(&hover_visible_flag);
        let float_docked_c = Arc::clone(&floating_docked_flag);
        let fullscreen_c = Arc::clone(&fullscreen_flag);
        let path_c = state_path.clone();

        std::thread::Builder::new()
            .name("monitor-collector".into())
            .spawn(move || {
                let mut collector = MetricsCollector::new();
                let mut sent_brand = false;
                let mut last_iface_refresh_at: Option<Instant> = None;
                wake_c.wait_timeout(Duration::from_millis(250));
                let mut next_sample_at = Instant::now();

                while !shutdown_c.load(Ordering::Acquire) {
                    let now = Instant::now();
                    let hover_visible = hover_vis_c.load(Ordering::Acquire);
                    let floating_docked = float_docked_c.load(Ordering::Acquire);
                    let is_fullscreen = fullscreen_c.load(Ordering::Acquire);

                    // 锁 1：检查节流落盘 + 判断是否立即采样并提取采集选项
                    let (state_to_save, sample_plan, sleep_hint_ms) = core_c
                        .lock()
                        .ok()
                        .map(|mut g| {
                            let to_save = if g.save_dirty {
                                let urgent_due = g
                                    .urgent_save_since
                                    .map(|t| now.duration_since(t) >= SAVE_DEBOUNCE)
                                    .unwrap_or(false);
                                let periodic_due =
                                    now.duration_since(g.last_saved_at) >= TRAFFIC_SAVE_INTERVAL;
                                if urgent_due || periodic_due {
                                    g.save_dirty = false;
                                    g.urgent_save_since = None;
                                    g.last_saved_at = now;
                                    Some(g.state.clone())
                                } else {
                                    None
                                }
                            } else {
                                None
                            };

                            let r_ms = g.state.config.refresh_ms.clamp(500, 5000);
                            let forced = g.force_sample;
                            let do_sample = forced || now >= next_sample_at;
                            let plan = if do_sample {
                                g.force_sample = false;
                                let r = g.reset_net_baseline;
                                g.reset_net_baseline = false;
                                let any_subs = g.has_active_subscribers(now);
                                let full_subs = g.has_full_subscribers();
                                let needs_full_now = g.has_pending_full_snapshot();
                                let cfg = &g.state.config;
                                let hide_all = cfg.hide_on_fullscreen && is_fullscreen;
                                let float_active = cfg.show_floating && !hide_all;
                                let tb_active = cfg.show_taskbar && !hide_all;
                                let float_normal = float_active && !floating_docked;
                                let slot_in_cfg = |k: &str| cfg.display_slots.iter().any(|s| s == k);
                                let slot_visible = |k: &str| {
                                    (tb_active || float_normal) && slot_in_cfg(k)
                                };
                                let need_metric = |k: &str| {
                                    full_subs || slot_visible(k) || (any_subs && slot_in_cfg(k))
                                };
                                let need_menu_ifaces =
                                    float_active || tb_active || cfg.show_tray_icon;
                                let refresh_ifaces = any_subs
                                    || (need_menu_ifaces
                                        && last_iface_refresh_at
                                            .map(|t| now.duration_since(t) >= Duration::from_secs(5))
                                            .unwrap_or(true));
                                if refresh_ifaces {
                                    last_iface_refresh_at = Some(now);
                                }
                                let opts = SampleOptions {
                                    collect_processes: full_subs || hover_visible,
                                    collect_process_disk_io: full_subs,
                                    collect_cpu_cores: full_subs,
                                    collect_history: needs_full_now
                                        || (float_normal && cfg.floating_layout == "detailed"),
                                    collect_brand: !sent_brand || needs_full_now,
                                    collect_disk_io: need_metric("disk_io"),
                                    collect_disk_usage: need_metric("disk_usage"),
                                    collect_temp: need_metric("cpu_temp")
                                        || hover_visible
                                        || cfg.alert_enabled,
                                    collect_gpu: need_metric("gpu"),
                                    collect_interfaces: refresh_ifaces,
                                };
                                Some((cfg.net_interface.clone(), r, opts, forced))
                            } else {
                                None
                            };

                            let mut hint = next_sample_at
                                .saturating_duration_since(now)
                                .min(Duration::from_millis(r_ms));
                            if let Some(since) = g.urgent_save_since {
                                let rem = SAVE_DEBOUNCE.saturating_sub(now.duration_since(since));
                                hint = hint.min(rem.max(Duration::from_millis(10)));
                            }
                            (to_save, plan, (r_ms, hint))
                        })
                        .unwrap_or((None, None, (1000, Duration::from_millis(1000))));

                    if let Some(snapshot_state) = state_to_save {
                        save_state(&path_c, &snapshot_state);
                    }

                    let mut wait_dur = sleep_hint_ms.1;
                    if let Some((iface, need_reset, opts, was_forced)) = sample_plan {
                        if need_reset {
                            collector.reset_baselines();
                        }
                        let (raw_snap, rx_d, tx_d) = collector.sample(&iface, opts);
                        let snap = Arc::new(raw_snap);

                        // 锁 2：使用采样完成后的时间戳做流量记账、告警冷却与订阅过期判断
                        let post_now = Instant::now();
                        let post = core_c.lock().ok().map(|mut g| {
                            let rolled = g.state.traffic.record_delta(rx_d, tx_d);
                            if rx_d > 0 || tx_d > 0 || rolled {
                                g.save_dirty = true;
                            }

                            let mut alerts = Vec::new();
                            if g.state.config.alert_enabled {
                                let cooldown = Duration::from_secs(60);
                                if snap.cpu_usage >= g.state.config.cpu_alert_threshold
                                    && g.last_cpu_alert
                                        .map(|t| post_now.duration_since(t) >= cooldown)
                                        .unwrap_or(true)
                                {
                                    g.last_cpu_alert = Some(post_now);
                                    alerts.push(PendingAlert {
                                        title: "CPU 占用过高",
                                        body: format!(
                                            "当前 CPU 占用 {:.1}%，已超过告警阈值 {:.0}%",
                                            snap.cpu_usage, g.state.config.cpu_alert_threshold
                                        ),
                                        level: "warning",
                                        tag: "monitor-cpu",
                                    });
                                }
                                if snap.mem_usage >= g.state.config.mem_alert_threshold
                                    && g.last_mem_alert
                                        .map(|t| post_now.duration_since(t) >= cooldown)
                                        .unwrap_or(true)
                                {
                                    g.last_mem_alert = Some(post_now);
                                    alerts.push(PendingAlert {
                                        title: "内存占用过高",
                                        body: format!(
                                            "当前内存占用 {:.1}%，已超过告警阈值 {:.0}%",
                                            snap.mem_usage, g.state.config.mem_alert_threshold
                                        ),
                                        level: "warning",
                                        tag: "monitor-mem",
                                    });
                                }
                                if let Some(temp) = snap.cpu_temp_c {
                                    if temp >= g.state.config.temp_alert_threshold
                                        && g.last_temp_alert
                                            .map(|t| post_now.duration_since(t) >= cooldown)
                                            .unwrap_or(true)
                                    {
                                        g.last_temp_alert = Some(post_now);
                                        alerts.push(PendingAlert {
                                            title: "硬件温度过高",
                                            body: format!(
                                                "当前处理器温度 {:.1}°C，已超过告警阈值 {:.0}°C",
                                                temp, g.state.config.temp_alert_threshold
                                            ),
                                            level: "error",
                                            tag: "monitor-temp",
                                        });
                                    }
                                }
                            }

                            let ts = g.traffic_summary_tuple();
                            let subs_now = g.has_active_subscribers(post_now);
                            let mut any_needs_full = rolled && subs_now;
                            if subs_now {
                                for sub in g.subscribers.values_mut() {
                                    if sub.needs_full {
                                        sub.needs_full = false;
                                        any_needs_full = true;
                                    }
                                }
                            }
                            let full_pack = if any_needs_full {
                                Some((
                                    g.state.config.clone(),
                                    g.state.traffic.clone(),
                                    g.theme.clone(),
                                    g.elevated,
                                ))
                            } else {
                                None
                            };
                            let tick_date = if subs_now && !any_needs_full {
                                g.state.traffic.today_date.clone()
                            } else {
                                String::new()
                            };
                            let period = Duration::from_millis(sleep_hint_ms.0);
                            let next_at = if was_forced || post_now >= next_sample_at + period {
                                post_now + period
                            } else {
                                next_sample_at + period
                            };
                            let mut next_wait = next_at.saturating_duration_since(post_now);
                            if let Some(since) = g.urgent_save_since {
                                let rem = SAVE_DEBOUNCE.saturating_sub(post_now.duration_since(since));
                                next_wait = next_wait.min(rem.max(Duration::from_millis(10)));
                            }
                            let hide_all_now = g.state.config.hide_on_fullscreen && is_fullscreen;
                            let want_float =
                                (g.state.config.show_floating && !hide_all_now)
                                    || g.state.config.show_tray_icon;
                            let want_tb = g.state.config.show_taskbar && !hide_all_now;
                            (alerts, ts, subs_now, full_pack, tick_date, next_at, next_wait, want_float, want_tb)
                        });

                        if let Some((alerts, ts, subs_now, full_pack, tick_date, next_at, next_wait, want_float, want_tb)) = post {
                            let (need_wake, cached_brand) = if let Ok(mut rs) = rs_c.lock() {
                                if !sent_brand && !snap.cpu_brand.is_empty() {
                                    rs.cpu_brand = snap.cpu_brand.clone();
                                    sent_brand = true;
                                }
                                if opts.collect_interfaces {
                                    rs.interfaces_snap = Some(Arc::clone(&snap));
                                }
                                rs.snapshot = Some(Arc::clone(&snap));
                                rs.traffic_summary = ts;
                                if want_float {
                                    rs.float_dirty = true;
                                }
                                if want_tb {
                                    rs.taskbar_dirty = true;
                                }
                                if hover_visible {
                                    rs.hover_dirty = true;
                                }
                                let brand = if full_pack.is_some() {
                                    rs.cpu_brand.clone()
                                } else {
                                    String::new()
                                };
                                (want_float || want_tb || hover_visible, brand)
                            } else {
                                (false, String::new())
                            };
                            if need_wake {
                                wake_native_shell();
                            }

                            for a in alerts {
                                host_send_notification(a.title, &a.body, a.level, a.tag);
                            }

                            if subs_now {
                                if let Some((cfg, tr, theme, elev)) = full_pack {
                                    emit_state_snapshot(&snap, &cached_brand, &cfg, &tr, &theme, elev);
                                } else {
                                    emit_tick_snapshot(
                                        &snap,
                                        TrafficSummary {
                                            today_date: &tick_date,
                                            today_rx: ts.0,
                                            today_tx: ts.1,
                                            month_rx: ts.2,
                                            month_tx: ts.3,
                                        },
                                    );
                                }
                            }
                            next_sample_at = next_at;
                            wait_dur = next_wait;
                        }
                    }

                    wake_c.wait_timeout(wait_dur);
                }
            })
            .ok();
    }

    // 3. 主线程运行平台原生零 WebView 渲染外壳
    let core_act = Arc::clone(&core);
    let rs_act = Arc::clone(&render_state);
    let wake_act = Arc::clone(&collector_wake);
    let on_action = Arc::new(move |act: ShellAction| {
        apply_action(&core_act, &rs_act, &wake_act, act);
    });

    run_native_shell(Arc::clone(&render_state), Arc::clone(&shutdown), on_action);

    // 4. 优雅退出落盘：仅当存在未保存变更时写入
    if let Ok(g) = core.lock() {
        if g.save_dirty {
            save_state(&state_path, &g.state);
        }
    };
}
