use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::config::{MonitorConfig, RuntimeTheme};
use crate::metrics::MetricsSnapshot;

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[derive(Debug, Clone)]
pub enum ShellAction {
    OpenMain(Option<String>),
    OpenSettings,
    ToggleFloating,
    ToggleTaskbar,
    ToggleLock,
    ToggleClickThrough,
    ToggleEdgeDockBall,
    CycleLayout,
    ResetTodayTraffic,
    ResetAllTraffic,
    SaveFloatingPosition(i32, i32),
    SaveTaskbarPosition(i32, i32),
    SetNetInterface(String),
    SetTaskbarLayout(String),
    /// 任务栏悬停弹卡刚由隐藏变为显示，用于唤醒采集线程立刻补采进程列表
    HoverOpened,
}

pub type ActionCallback = Arc<dyn Fn(ShellAction) + Send + Sync>;

pub struct SharedRenderState {
    pub snapshot: Option<Arc<MetricsSnapshot>>,
    /// 最近一次包含完整网卡列表的快照，供常驻无订阅态右键菜单复用（避免每秒克隆网卡名 Vec）
    pub interfaces_snap: Option<Arc<MetricsSnapshot>>,
    pub cpu_brand: String,
    /// (today_rx, today_tx, month_rx, month_tx)，避免悬停弹卡每次克隆 35 天 daily 数组
    pub traffic_summary: (u64, u64, u64, u64),
    pub config: MonitorConfig,
    pub theme: RuntimeTheme,
    pub fullscreen: bool,
    pub float_dirty: bool,
    pub taskbar_dirty: bool,
    pub hover_dirty: bool,
    pub force_reposition: bool,
    pub hover_visible: Arc<AtomicBool>,
    pub floating_docked: Arc<AtomicBool>,
    pub fullscreen_flag: Arc<AtomicBool>,
}

impl SharedRenderState {
    pub fn mark_all_dirty(&mut self) {
        self.float_dirty = true;
        self.taskbar_dirty = true;
        self.hover_dirty = true;
    }
}

pub fn wake_native_shell() {
    #[cfg(target_os = "windows")]
    windows::wake();
}

pub fn run_native_shell(
    shared: Arc<Mutex<SharedRenderState>>,
    shutdown: Arc<AtomicBool>,
    on_action: ActionCallback,
) {
    #[cfg(target_os = "windows")]
    windows::run_loop(shared, shutdown, on_action);

    #[cfg(target_os = "macos")]
    macos::run_loop(shared, shutdown, on_action);

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    linux::run_loop(shared, shutdown, on_action);
}
