use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::platform::{ActionCallback, SharedRenderState};
use crate::renderer::FluentRenderer;

/// macOS 原生薄壳：持续使用共享 tiny-skia 渲染器生成帧缓冲，
/// 后续可直接挂接 NSStatusBar / NSWindow 原生句柄；当前稳定运行于无头低内存常驻模式。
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
                        let _pm = renderer.render_floating(snap, &guard.config, &guard.theme, 2.0);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}
