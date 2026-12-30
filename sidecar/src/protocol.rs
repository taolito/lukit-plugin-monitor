use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{MonitorConfig, RuntimeTheme, TrafficHistory, TrafficSummary};
use crate::metrics::{HistoryPoint, MetricsSnapshot, NetInterfaceSnapshot, ProcessMetric};

static STDOUT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static REQ_SEQ: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static JSON_BUF: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(4096));
}

fn write_json_line<T: Serialize>(value: &T) {
    JSON_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        if serde_json::to_writer(&mut *buf, value).is_err() {
            return;
        }
        buf.push(b'\n');
        let lock = STDOUT_LOCK.get_or_init(|| Mutex::new(()));
        let Ok(_guard) = lock.lock() else {
            return;
        };
        let mut out = io::stdout().lock();
        let _ = out.write_all(&buf);
        let _ = out.flush();
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FullMetrics<'a> {
    timestamp_ms: u64,
    cpu_usage: f32,
    cpu_cores: &'a [f32],
    cpu_brand: &'a str,
    mem_used_bytes: u64,
    mem_total_bytes: u64,
    mem_usage: f32,
    net_rx_bps: u64,
    net_tx_bps: u64,
    active_interface: &'a str,
    interfaces: &'a [NetInterfaceSnapshot],
    disk_read_bps: u64,
    disk_write_bps: u64,
    disk_used_bytes: u64,
    disk_total_bytes: u64,
    cpu_temp_c: Option<f32>,
    gpu_usage: Option<f32>,
    top_processes: &'a [ProcessMetric],
    history: &'a [HistoryPoint],
    uptime_secs: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TickMetrics<'a> {
    timestamp_ms: u64,
    cpu_usage: f32,
    cpu_cores: &'a [f32],
    mem_used_bytes: u64,
    mem_total_bytes: u64,
    mem_usage: f32,
    net_rx_bps: u64,
    net_tx_bps: u64,
    active_interface: &'a str,
    interfaces: &'a [NetInterfaceSnapshot],
    disk_read_bps: u64,
    disk_write_bps: u64,
    disk_used_bytes: u64,
    disk_total_bytes: u64,
    cpu_temp_c: Option<f32>,
    gpu_usage: Option<f32>,
    top_processes: &'a [ProcessMetric],
    latest_point: HistoryPoint,
    uptime_secs: u64,
}

#[derive(Serialize)]
struct StateSnapshotMsg<'a> {
    #[serde(rename = "type")]
    msg_type: &'static str,
    snapshot: FullMetrics<'a>,
    config: &'a MonitorConfig,
    traffic: &'a TrafficHistory,
    theme: &'a RuntimeTheme,
    elevated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TickSnapshotMsg<'a> {
    #[serde(rename = "type")]
    msg_type: &'static str,
    snapshot: TickMetrics<'a>,
    traffic_summary: TrafficSummary<'a>,
}

#[derive(Serialize)]
struct ConfigUpdatedMsg<'a> {
    #[serde(rename = "type")]
    msg_type: &'static str,
    config: &'a MonitorConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    traffic: Option<&'a TrafficHistory>,
}

#[derive(Serialize)]
struct HostCallMsg<'a> {
    #[serde(rename = "type")]
    msg_type: &'static str,
    #[serde(rename = "requestId")]
    request_id: String,
    action: &'a str,
    payload: Value,
}

pub fn emit_state_snapshot(
    snapshot: &MetricsSnapshot,
    cpu_brand: &str,
    config: &MonitorConfig,
    traffic: &TrafficHistory,
    theme: &RuntimeTheme,
    elevated: bool,
) {
    let brand = if !snapshot.cpu_brand.is_empty() {
        snapshot.cpu_brand.as_str()
    } else {
        cpu_brand
    };
    write_json_line(&StateSnapshotMsg {
        msg_type: "monitor:snapshot",
        snapshot: FullMetrics {
            timestamp_ms: snapshot.timestamp_ms,
            cpu_usage: snapshot.cpu_usage,
            cpu_cores: &snapshot.cpu_cores,
            cpu_brand: brand,
            mem_used_bytes: snapshot.mem_used_bytes,
            mem_total_bytes: snapshot.mem_total_bytes,
            mem_usage: snapshot.mem_usage,
            net_rx_bps: snapshot.net_rx_bps,
            net_tx_bps: snapshot.net_tx_bps,
            active_interface: &snapshot.active_interface,
            interfaces: &snapshot.interfaces,
            disk_read_bps: snapshot.disk_read_bps,
            disk_write_bps: snapshot.disk_write_bps,
            disk_used_bytes: snapshot.disk_used_bytes,
            disk_total_bytes: snapshot.disk_total_bytes,
            cpu_temp_c: snapshot.cpu_temp_c,
            gpu_usage: snapshot.gpu_usage,
            top_processes: &snapshot.top_processes,
            history: &snapshot.history,
            uptime_secs: snapshot.uptime_secs,
        },
        config,
        traffic,
        theme,
        elevated,
    });
}

/// 常规采样仅向已订阅前端推送轻量指标快照与流量摘要，省略静态 cpuBrand、60 点 history 与 35 天 daily 数组
pub fn emit_tick_snapshot(snapshot: &MetricsSnapshot, traffic_summary: TrafficSummary<'_>) {
    write_json_line(&TickSnapshotMsg {
        msg_type: "monitor:tick",
        snapshot: TickMetrics {
            timestamp_ms: snapshot.timestamp_ms,
            cpu_usage: snapshot.cpu_usage,
            cpu_cores: &snapshot.cpu_cores,
            mem_used_bytes: snapshot.mem_used_bytes,
            mem_total_bytes: snapshot.mem_total_bytes,
            mem_usage: snapshot.mem_usage,
            net_rx_bps: snapshot.net_rx_bps,
            net_tx_bps: snapshot.net_tx_bps,
            active_interface: &snapshot.active_interface,
            interfaces: &snapshot.interfaces,
            disk_read_bps: snapshot.disk_read_bps,
            disk_write_bps: snapshot.disk_write_bps,
            disk_used_bytes: snapshot.disk_used_bytes,
            disk_total_bytes: snapshot.disk_total_bytes,
            cpu_temp_c: snapshot.cpu_temp_c,
            gpu_usage: snapshot.gpu_usage,
            top_processes: &snapshot.top_processes,
            latest_point: snapshot.latest_point,
            uptime_secs: snapshot.uptime_secs,
        },
        traffic_summary,
    });
}

pub fn emit_config_updated(config: &MonitorConfig, traffic: Option<&TrafficHistory>) {
    write_json_line(&ConfigUpdatedMsg {
        msg_type: "monitor:config",
        config,
        traffic,
    });
}

pub fn send_host_call(action: &str, payload: Value) {
    let req_id = format!("mon-{}", REQ_SEQ.fetch_add(1, Ordering::Relaxed));
    write_json_line(&HostCallMsg {
        msg_type: "lukit:host-call",
        request_id: req_id,
        action,
        payload,
    });
}

pub fn host_open_plugin(route: Option<&str>) {
    let mut payload = serde_json::Map::new();
    payload.insert("pageId".to_string(), json!("main"));
    if let Some(r) = route {
        payload.insert("route".to_string(), json!(r));
    }
    send_host_call("host.openPlugin", Value::Object(payload));
}

pub fn host_open_settings() {
    send_host_call("host.openSettings", json!({}));
}

pub fn host_send_notification(title: &str, body: &str, level: &str, tag: &str) {
    send_host_call(
        "notification.send",
        json!({
            "title": title,
            "body": body,
            "level": level,
            "tag": tag,
        }),
    );
}

/// 仅在启动时注册一次静态托盘快捷菜单，避免在每次配置变更时反复触发宿主后台线程重建托盘菜单
pub fn host_sync_tray_menu() {
    let items = json!([
        { "id": "open-main", "label": "打开监控主面板" },
        { "id": "open-settings", "label": "监控偏好设置" },
        { "id": "sep-1", "separator": true },
        { "id": "toggle-floating", "label": "显示 / 隐藏桌面悬浮窗" },
        { "id": "toggle-taskbar", "label": "显示 / 隐藏任务栏监控条" },
        { "id": "toggle-lock", "label": "锁定 / 解锁悬浮窗位置" },
        { "id": "toggle-click-through", "label": "开关鼠标穿透（按住 Ctrl 交互）" },
        { "id": "sep-2", "separator": true },
        { "id": "cycle-layout", "label": "切换悬浮窗布局" },
        { "id": "reset-today", "label": "重置今日流量" }
    ]);
    send_host_call("tray.setMenu", json!({ "items": items }));
}
