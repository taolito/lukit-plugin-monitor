use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use crate::config::{MonitorConfig, RuntimeTheme, TrafficHistory};
use crate::metrics::MetricsSnapshot;

static STDOUT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static REQ_SEQ: AtomicU64 = AtomicU64::new(1);

fn write_json_line(value: &Value) {
    let lock = STDOUT_LOCK.get_or_init(|| Mutex::new(()));
    let Ok(_guard) = lock.lock() else {
        return;
    };
    if let Ok(line) = serde_json::to_string(value) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

pub fn emit_state_snapshot(
    snapshot: &MetricsSnapshot,
    config: &MonitorConfig,
    traffic: &TrafficHistory,
    theme: &RuntimeTheme,
    elevated: bool,
) {
    write_json_line(&json!({
        "type": "monitor:snapshot",
        "snapshot": snapshot,
        "config": config,
        "traffic": traffic,
        "theme": theme,
        "elevated": elevated,
    }));
}

pub fn emit_config_updated(config: &MonitorConfig, traffic: &TrafficHistory) {
    write_json_line(&json!({
        "type": "monitor:config",
        "config": config,
        "traffic": traffic,
    }));
}

pub fn send_host_call(action: &str, payload: Value) {
    let req_id = format!("mon-{}", REQ_SEQ.fetch_add(1, Ordering::Relaxed));
    write_json_line(&json!({
        "type": "lukit:host-call",
        "requestId": req_id,
        "action": action,
        "payload": payload,
    }));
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
pub fn host_sync_tray_menu(_config: &MonitorConfig) {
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
