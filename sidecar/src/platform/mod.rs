use std::sync::{Arc, Mutex};

use crate::config::{MonitorConfig, RuntimeTheme, TrafficHistory};
use crate::metrics::MetricsSnapshot;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
mod linux;

#[allow(dead_code)]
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
    SaveFloatingPosition(i32, i32),
    SaveTaskbarPosition(i32, i32),
    SetNetInterface(String),
    SetTaskbarLayout(String),
}

pub type ActionCallback = Arc<dyn Fn(ShellAction) + Send + Sync>;

pub struct SharedRenderState {
    pub snapshot: Option<MetricsSnapshot>,
    pub traffic: TrafficHistory,
    pub config: MonitorConfig,
    pub theme: RuntimeTheme,
    pub fullscreen: bool,
    pub dirty: bool,
}

pub fn run_native_shell(
    shared: Arc<Mutex<SharedRenderState>>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    on_action: ActionCallback,
) {
    #[cfg(target_os = "windows")]
    windows::run_loop(shared, shutdown, on_action);

    #[cfg(target_os = "macos")]
    macos::run_loop(shared, shutdown, on_action);

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    linux::run_loop(shared, shutdown, on_action);
}
