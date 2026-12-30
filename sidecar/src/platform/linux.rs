use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::platform::{ActionCallback, SharedRenderState};

/// Linux 平台原生薄壳：当前版本暂无原生桌面悬浮层实现，
/// 不再空转执行 tiny-skia 软渲染与加载中文字体，避免无意义的 CPU 与内存占用。
pub fn run_loop(
    _shared: Arc<Mutex<SharedRenderState>>,
    shutdown: Arc<AtomicBool>,
    _on_action: ActionCallback,
) {
    while !shutdown.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(250));
    }
}
