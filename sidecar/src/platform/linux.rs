use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::platform::{ActionCallback, SharedRenderState};
use crate::renderer::FluentRenderer;

/// Linux 平台原生薄壳：使用共享 tiny-skia 渲染器准备帧缓冲，
/// 兼容 X11/Wayland 无头常驻采集并通过 Lukit 主面板与托盘菜单交互。
pub fn run_loop(
    shared: Arc<Mutex<SharedRenderState>>,
    shutdown: Arc<AtomicBool>,
    _on_action: ActionCallback,
) {
    let renderer = FluentRenderer::new();
    while !shutdown.load(Ordering::Acquire) {
        if let Ok(mut guard) = shared.lock() {
            if guard.dirty {
                guard.dirty = false;
                if let Some(ref snap) = guard.snapshot {
                    if guard.config.show_floating && !(guard.config.hide_on_fullscreen && guard.fullscreen) {
                        let _pm = renderer.render_floating(snap, &guard.config, &guard.theme, 1.0);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}
