use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Local};
use serde::{Deserialize, Serialize};

fn clamp_finite(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

pub fn is_valid_hex_color(hex: &str) -> bool {
    let bytes = hex.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

pub fn is_valid_slot(s: &str) -> bool {
    matches!(
        s,
        "net_up" | "net_down" | "cpu" | "mem" | "gpu" | "disk_usage" | "disk_io" | "cpu_temp"
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// "auto" | "all" | specific network adapter name
    pub net_interface: String,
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
        self.opacity = clamp_finite(self.opacity, 0.35, 1.0, 0.94);
        self.refresh_ms = self.refresh_ms.clamp(500, 5000);
        self.cpu_alert_threshold = clamp_finite(self.cpu_alert_threshold, 50.0, 100.0, 90.0);
        self.mem_alert_threshold = clamp_finite(self.mem_alert_threshold, 50.0, 100.0, 90.0);
        self.temp_alert_threshold = clamp_finite(self.temp_alert_threshold, 50.0, 110.0, 85.0);
        if !matches!(
            self.floating_layout.as_str(),
            "compact" | "detailed" | "horizontal"
        ) {
            self.floating_layout = "compact".to_string();
        }
        if !matches!(self.speed_unit.as_str(), "bytes" | "bits") {
            self.speed_unit = "bytes".to_string();
        }
        if !matches!(
            self.taskbar_layout.as_str(),
            "standard" | "net_only" | "horizontal"
        ) {
            self.taskbar_layout = "standard".to_string();
        }
        if !matches!(self.taskbar_monitor.as_str(), "primary" | "secondary") {
            self.taskbar_monitor = "primary".to_string();
        }
        if !matches!(self.taskbar_position.as_str(), "left" | "right" | "custom") {
            self.taskbar_position = "left".to_string();
        }
        self.taskbar_offset_x = self.taskbar_offset_x.clamp(-400, 1200);
        if !matches!(
            self.taskbar_bg_mode.as_str(),
            "transparent" | "auto" | "custom"
        ) {
            self.taskbar_bg_mode = "transparent".to_string();
        }
        self.taskbar_bg_opacity = clamp_finite(self.taskbar_bg_opacity, 0.0, 1.0, 0.0);
        if !is_valid_hex_color(&self.taskbar_bg_color) {
            self.taskbar_bg_color = "#14161A".to_string();
        }
        let default_slots = ["net_up", "net_down", "cpu", "mem"];
        if self.display_slots.len() != 4 {
            let mut fixed = Vec::with_capacity(4);
            for (i, fallback) in default_slots.iter().enumerate() {
                let v = self
                    .display_slots
                    .get(i)
                    .map(|s| s.as_str())
                    .filter(|s| is_valid_slot(s))
                    .unwrap_or(fallback);
                fixed.push(v.to_string());
            }
            self.display_slots = fixed;
        } else {
            for (i, fallback) in default_slots.iter().enumerate() {
                if !is_valid_slot(&self.display_slots[i]) {
                    self.display_slots[i] = (*fallback).to_string();
                }
            }
        }
        self.metric_labels.retain(|k, v| {
            let trimmed = v.trim();
            if !is_valid_slot(k) || trimmed.is_empty() {
                return false;
            }
            let char_count = trimmed.chars().count();
            if char_count > 8 {
                *v = trimmed.chars().take(8).collect();
            } else if trimmed.len() != v.len() {
                *v = trimmed.to_string();
            }
            true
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficSummary<'a> {
    pub today_date: &'a str,
    pub today_rx: u64,
    pub today_tx: u64,
    pub month_rx: u64,
    pub month_tx: u64,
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
    #[serde(skip)]
    cached_ymd: (i32, u32, u32),
}

impl TrafficHistory {
    fn current_ymd() -> (i32, u32, u32) {
        let now = Local::now().date_naive();
        (now.year(), now.month(), now.day())
    }

    fn format_ymd((y, m, d): (i32, u32, u32)) -> String {
        format!("{y:04}-{m:02}-{d:02}")
    }

    fn ensure_today_date(&mut self, ymd: (i32, u32, u32)) -> bool {
        let today = Self::format_ymd(ymd);
        self.cached_ymd = ymd;
        if self.today_date != today {
            self.today_date = today;
            if let Some(entry) = self.daily.iter().find(|d| d.date == self.today_date) {
                self.today_rx = entry.rx_bytes;
                self.today_tx = entry.tx_bytes;
            } else {
                self.today_rx = 0;
                self.today_tx = 0;
            }
            true
        } else {
            false
        }
    }

    /// 记录一次流量增量；同日热路径为 O(1) 且零堆分配，返回是否发生了跨天切换
    pub fn record_delta(&mut self, rx_delta: u64, tx_delta: u64) -> bool {
        let ymd = Self::current_ymd();
        let rolled_day = if self.cached_ymd == ymd && !self.today_date.is_empty() {
            false
        } else {
            self.ensure_today_date(ymd)
        };

        self.today_rx = self.today_rx.saturating_add(rx_delta);
        self.today_tx = self.today_tx.saturating_add(tx_delta);

        let fast_hit = if let Some(last) = self.daily.last_mut() {
            if last.date == self.today_date {
                last.rx_bytes = self.today_rx;
                last.tx_bytes = self.today_tx;
                true
            } else {
                false
            }
        } else {
            false
        };

        if fast_hit && !rolled_day {
            self.month_rx = self.month_rx.saturating_add(rx_delta);
            self.month_tx = self.month_tx.saturating_add(tx_delta);
            return false;
        }

        // 清空全部记录后在 0 流量 tick 上不主动生成空的 0 B 今日占位条目，保持与前端一致
        if rx_delta == 0 && tx_delta == 0 && !fast_hit {
            if rolled_day {
                self.recompute_month_for(ymd);
            }
            return rolled_day;
        }

        if !fast_hit {
            if let Some(entry) = self.daily.iter_mut().find(|d| d.date == self.today_date) {
                entry.rx_bytes = self.today_rx;
                entry.tx_bytes = self.today_tx;
            } else {
                self.daily.push(DailyTrafficEntry {
                    date: self.today_date.clone(),
                    rx_bytes: self.today_rx,
                    tx_bytes: self.today_tx,
                });
            }
            self.daily.sort_by(|a, b| a.date.cmp(&b.date));
            if self.daily.len() > 35 {
                let drain_count = self.daily.len() - 35;
                self.daily.drain(0..drain_count);
            }
        }

        self.recompute_month_for(ymd);
        rolled_day
    }

    pub fn recompute_month(&mut self) {
        let ymd = Self::current_ymd();
        // 先确保 today_date 已与当前自然日对齐，避免 cached_ymd 误标为今天导致跨天漏切换
        self.ensure_today_date(ymd);
        self.recompute_month_for(ymd);
    }

    fn recompute_month_for(&mut self, (y, m, _): (i32, u32, u32)) {
        let month_prefix = format!("{y:04}-{m:02}");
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
        let ymd = Self::current_ymd();
        self.cached_ymd = ymd;
        self.today_date = Self::format_ymd(ymd);
        self.today_rx = 0;
        self.today_tx = 0;
        if let Some(entry) = self.daily.iter_mut().find(|d| d.date == self.today_date) {
            entry.rx_bytes = 0;
            entry.tx_bytes = 0;
        }
        self.recompute_month_for(ymd);
    }

    pub fn reset_all(&mut self) {
        let ymd = Self::current_ymd();
        self.cached_ymd = ymd;
        self.today_date = Self::format_ymd(ymd);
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
        let accent = if is_valid_hex_color(&accent_env) {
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
    state.traffic.daily.sort_by(|a, b| a.date.cmp(&b.date));
    state.traffic.recompute_month();
    state
}

pub fn save_state(path: &Path, state: &PersistedState) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json_bytes) = serde_json::to_vec(state) {
        let tmp = path
            .parent()
            .map(|p| p.join(".tmp-monitor-state.json"))
            .unwrap_or_else(|| path.with_extension("json.tmp"));
        if fs::write(&tmp, &json_bytes).is_ok() {
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::write(path, &json_bytes);
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::write(path, &json_bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_rejects_nan_and_invalid_hex() {
        let mut cfg = MonitorConfig::default();
        cfg.opacity = f32::NAN;
        cfg.taskbar_bg_opacity = f32::INFINITY;
        cfg.cpu_alert_threshold = f32::NAN;
        cfg.taskbar_bg_color = "#zzzzzz".to_string();
        cfg.metric_labels.insert("cpu".into(), "1234567890".into());
        cfg.metric_labels.insert("bad_key".into(), "X".into());
        cfg.sanitize();
        assert_eq!(cfg.opacity, 0.94);
        assert_eq!(cfg.taskbar_bg_opacity, 0.0);
        assert_eq!(cfg.cpu_alert_threshold, 90.0);
        assert_eq!(cfg.taskbar_bg_color, "#14161A");
        assert_eq!(cfg.metric_labels.get("cpu").map(String::as_str), Some("12345678"));
        assert!(!cfg.metric_labels.contains_key("bad_key"));
    }

    #[test]
    fn traffic_record_delta_updates_in_place() {
        let mut th = TrafficHistory::default();
        assert!(th.record_delta(100, 20));
        assert!(!th.record_delta(50, 10));
        assert_eq!(th.today_rx, 150);
        assert_eq!(th.today_tx, 30);
        assert_eq!(th.month_rx, 150);
        assert_eq!(th.month_tx, 30);
        assert_eq!(th.daily.len(), 1);

        th.reset_all();
        assert!(!th.record_delta(0, 0));
        assert!(th.daily.is_empty());
    }

    #[test]
    fn load_state_rolls_stale_date_properly() {
        let tmp_path = std::env::temp_dir().join(format!(
            "lukit-monitor-test-stale-{}.json",
            std::process::id()
        ));
        let stale = PersistedState {
            config: MonitorConfig::default(),
            traffic: TrafficHistory {
                today_date: "2020-01-01".to_string(),
                today_rx: 999,
                today_tx: 888,
                month_rx: 999,
                month_tx: 888,
                daily: vec![DailyTrafficEntry {
                    date: "2020-01-01".to_string(),
                    rx_bytes: 999,
                    tx_bytes: 888,
                }],
                cached_ymd: (0, 0, 0),
            },
        };
        save_state(&tmp_path, &stale);
        let mut loaded = load_state(&tmp_path);
        let _ = fs::remove_file(&tmp_path);

        assert_ne!(loaded.traffic.today_date, "2020-01-01");
        assert_eq!(loaded.traffic.today_rx, 0);
        assert_eq!(loaded.traffic.today_tx, 0);
        assert!(!loaded.traffic.record_delta(42, 7));
        assert_eq!(loaded.traffic.today_rx, 42);
        assert_eq!(loaded.traffic.today_tx, 7);
        assert_eq!(loaded.traffic.daily.last().unwrap().rx_bytes, 42);
        assert_eq!(loaded.traffic.daily[0].rx_bytes, 999);
    }
}
