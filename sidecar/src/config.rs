use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitorConfig {
    pub show_floating: bool,
    pub show_taskbar: bool,
    pub lock_position: bool,
    pub click_through: bool,
    pub hide_on_fullscreen: bool,
    pub always_on_top: bool,
    pub edge_dock_ball: bool,
    pub opacity: f32,
    pub floating_x: Option<i32>,
    pub floating_y: Option<i32>,
    /// "compact" | "detailed" | "horizontal"
    pub floating_layout: String,
    /// "standard" | "net_only" | "horizontal"
    pub taskbar_layout: String,
    /// "primary" | "secondary"
    pub taskbar_monitor: String,
    /// "left" | "right" | "custom"
    pub taskbar_position: String,
    pub taskbar_offset_x: i32,
    pub taskbar_x: Option<i32>,
    pub taskbar_y: Option<i32>,
    /// "transparent" | "auto" | "custom"
    pub taskbar_bg_mode: String,
    pub taskbar_bg_color: String,
    pub taskbar_bg_opacity: f32,
    pub refresh_ms: u64,
    /// "bytes" | "bits"
    pub speed_unit: String,
    /// "all" or specific network adapter name
    pub net_interface: String,
    /// Subset of ["net_up", "net_down", "cpu", "mem", "gpu", "disk_usage", "disk_io", "cpu_temp"]
    pub visible_metrics: Vec<String>,
    /// 4 个展示槽位：[左上, 左下, 右上, 右下]，默认 ["net_up", "net_down", "cpu", "mem"]
    pub display_slots: Vec<String>,
    /// 自定义指标前缀文字（例如 {"mem": "内存", "gpu": "显卡"}），留空使用默认前缀
    pub metric_labels: HashMap<String, String>,
    pub alert_enabled: bool,
    pub cpu_alert_threshold: f32,
    pub mem_alert_threshold: f32,
    pub temp_alert_threshold: f32,
    pub show_tray_icon: bool,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            show_floating: true,
            show_taskbar: true,
            lock_position: false,
            click_through: false,
            hide_on_fullscreen: true,
            always_on_top: true,
            edge_dock_ball: true,
            opacity: 0.94,
            floating_x: None,
            floating_y: None,
            floating_layout: "compact".to_string(),
            taskbar_layout: "standard".to_string(),
            taskbar_monitor: "primary".to_string(),
            taskbar_position: "left".to_string(),
            taskbar_offset_x: 0,
            taskbar_x: None,
            taskbar_y: None,
            taskbar_bg_mode: "transparent".to_string(),
            taskbar_bg_color: "#14161A".to_string(),
            taskbar_bg_opacity: 0.0,
            refresh_ms: 1000,
            speed_unit: "bytes".to_string(),
            net_interface: "auto".to_string(),
            visible_metrics: vec![
                "net_up".to_string(),
                "net_down".to_string(),
                "cpu".to_string(),
                "mem".to_string(),
            ],
            display_slots: vec![
                "net_up".to_string(),
                "net_down".to_string(),
                "cpu".to_string(),
                "mem".to_string(),
            ],
            metric_labels: HashMap::new(),
            alert_enabled: true,
            cpu_alert_threshold: 90.0,
            mem_alert_threshold: 90.0,
            temp_alert_threshold: 85.0,
            show_tray_icon: false,
        }
    }
}

impl MonitorConfig {
    pub fn sanitize(&mut self) {
        self.opacity = self.opacity.clamp(0.35, 1.0);
        self.refresh_ms = self.refresh_ms.clamp(500, 5000);
        self.cpu_alert_threshold = self.cpu_alert_threshold.clamp(50.0, 100.0);
        self.mem_alert_threshold = self.mem_alert_threshold.clamp(50.0, 100.0);
        self.temp_alert_threshold = self.temp_alert_threshold.clamp(50.0, 110.0);
        if !matches!(
            self.floating_layout.as_str(),
            "compact" | "detailed" | "horizontal"
        ) {
            self.floating_layout = "compact".to_string();
        }
        if !matches!(self.speed_unit.as_str(), "bytes" | "bits") {
            self.speed_unit = "bytes".to_string();
        }
        if !matches!(self.taskbar_layout.as_str(), "standard" | "net_only" | "horizontal") {
            self.taskbar_layout = "standard".to_string();
        }
        if !matches!(self.taskbar_monitor.as_str(), "primary" | "secondary") {
            self.taskbar_monitor = "primary".to_string();
        }
        if !matches!(self.taskbar_position.as_str(), "left" | "right" | "custom") {
            self.taskbar_position = "left".to_string();
        }
        self.taskbar_offset_x = self.taskbar_offset_x.clamp(-400, 1200);
        if !matches!(self.taskbar_bg_mode.as_str(), "transparent" | "auto" | "custom") {
            self.taskbar_bg_mode = "transparent".to_string();
        }
        self.taskbar_bg_opacity = self.taskbar_bg_opacity.clamp(0.0, 1.0);
        if !(self.taskbar_bg_color.starts_with('#') && self.taskbar_bg_color.len() == 7) {
            self.taskbar_bg_color = "#14161A".to_string();
        }
        if self.visible_metrics.is_empty() {
            self.visible_metrics = vec![
                "net_up".to_string(),
                "net_down".to_string(),
                "cpu".to_string(),
                "mem".to_string(),
            ];
        }
        let default_slots = ["net_up", "net_down", "cpu", "mem"];
        let valid_slot = |s: &str| {
            matches!(
                s,
                "net_up" | "net_down" | "cpu" | "mem" | "gpu" | "disk_usage" | "disk_io" | "cpu_temp"
            )
        };
        if self.display_slots.len() != 4 {
            let mut fixed = Vec::with_capacity(4);
            for i in 0..4 {
                let v = self
                    .display_slots
                    .get(i)
                    .map(|s| s.as_str())
                    .filter(|s| valid_slot(s))
                    .unwrap_or(default_slots[i]);
                fixed.push(v.to_string());
            }
            self.display_slots = fixed;
        } else {
            for i in 0..4 {
                if !valid_slot(&self.display_slots[i]) {
                    self.display_slots[i] = default_slots[i].to_string();
                }
            }
        }
        self.metric_labels.retain(|k, v| {
            let trimmed = v.trim();
            if !valid_slot(k) || trimmed.is_empty() {
                false
            } else {
                let capped: String = trimmed.chars().take(8).collect();
                *v = capped;
                true
            }
        });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyTrafficEntry {
    pub date: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TrafficHistory {
    pub today_date: String,
    pub today_rx: u64,
    pub today_tx: u64,
    pub month_rx: u64,
    pub month_tx: u64,
    pub daily: Vec<DailyTrafficEntry>,
}

impl TrafficHistory {
    pub fn record_delta(&mut self, rx_delta: u64, tx_delta: u64) {
        let today = Local::now().format("%Y-%m-%d").to_string();
        if self.today_date != today {
            self.today_date = today.clone();
            if let Some(entry) = self.daily.iter().find(|d| d.date == today) {
                self.today_rx = entry.rx_bytes;
                self.today_tx = entry.tx_bytes;
            } else {
                self.today_rx = 0;
                self.today_tx = 0;
            }
        }

        self.today_rx = self.today_rx.saturating_add(rx_delta);
        self.today_tx = self.today_tx.saturating_add(tx_delta);

        if let Some(entry) = self.daily.iter_mut().find(|d| d.date == today) {
            entry.rx_bytes = self.today_rx;
            entry.tx_bytes = self.today_tx;
        } else {
            self.daily.push(DailyTrafficEntry {
                date: today.clone(),
                rx_bytes: self.today_rx,
                tx_bytes: self.today_tx,
            });
        }

        self.daily.sort_by(|a, b| a.date.cmp(&b.date));
        if self.daily.len() > 35 {
            let drain_count = self.daily.len() - 35;
            self.daily.drain(0..drain_count);
        }

        self.recompute_month();
    }

    pub fn recompute_month(&mut self) {
        let month_prefix = Local::now().format("%Y-%m").to_string();
        let mut m_rx = 0u64;
        let mut m_tx = 0u64;
        for d in &self.daily {
            if d.date.starts_with(&month_prefix) {
                m_rx = m_rx.saturating_add(d.rx_bytes);
                m_tx = m_tx.saturating_add(d.tx_bytes);
            }
        }
        self.month_rx = m_rx;
        self.month_tx = m_tx;
    }

    pub fn reset_today(&mut self) {
        let today = Local::now().format("%Y-%m-%d").to_string();
        self.today_date = today.clone();
        self.today_rx = 0;
        self.today_tx = 0;
        if let Some(entry) = self.daily.iter_mut().find(|d| d.date == today) {
            entry.rx_bytes = 0;
            entry.tx_bytes = 0;
        }
        self.recompute_month();
    }

    pub fn reset_all(&mut self) {
        self.today_date = Local::now().format("%Y-%m-%d").to_string();
        self.today_rx = 0;
        self.today_tx = 0;
        self.month_rx = 0;
        self.month_tx = 0;
        self.daily.clear();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedState {
    pub config: MonitorConfig,
    pub traffic: TrafficHistory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeTheme {
    pub mode: String,     // "dark" | "light"
    pub material: String, // "mica" | "acrylic"
    pub accent: String,   // "#68C6F8" | "#0B66C3"
}

impl RuntimeTheme {
    pub fn from_env() -> Self {
        let raw_theme = std::env::var("LUKIT_THEME").unwrap_or_else(|_| "dark".to_string());
        let mode = resolve_theme_mode(&raw_theme);
        let material = std::env::var("LUKIT_MATERIAL").unwrap_or_else(|_| "mica".to_string());
        let accent_env = std::env::var("LUKIT_ACCENT").unwrap_or_default();
        let accent = if accent_env.starts_with('#') && accent_env.len() == 7 {
            accent_env
        } else if mode == "light" {
            "#0B66C3".to_string()
        } else {
            "#68C6F8".to_string()
        };
        Self {
            mode,
            material,
            accent,
        }
    }
}

pub fn resolve_theme_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "light" => "light".to_string(),
        "dark" => "dark".to_string(),
        _ => "dark".to_string(),
    }
}

/// 将 Sidecar 持久化状态放在 `blobs/` 子目录下，避免写入插件根目录触发 Lukit watcher.rs 热重载误杀
pub fn state_file_path() -> PathBuf {
    if let Ok(dir) = std::env::var("LUKIT_PLUGIN_DATA_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("blobs")
                .join("monitor-state.json");
        }
    }
    std::env::temp_dir().join("lukit-plugin-monitor-state.json")
}

pub fn load_state(path: &Path) -> PersistedState {
    let mut state = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<PersistedState>(&s).ok())
        .unwrap_or_default();
    state.config.sanitize();
    if state.traffic.today_date.is_empty() {
        state.traffic.today_date = Local::now().format("%Y-%m-%d").to_string();
    }
    state.traffic.recompute_month();
    state
}

pub fn save_state(path: &Path, state: &PersistedState) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json_str) = serde_json::to_string_pretty(state) {
        let tmp = path
            .parent()
            .map(|p| p.join(".tmp-monitor-state.json"))
            .unwrap_or_else(|| path.with_extension("json.tmp"));
        if fs::write(&tmp, &json_str).is_ok() {
            let _ = fs::rename(&tmp, path);
        } else {
            let _ = fs::write(path, &json_str);
        }
    }
}
