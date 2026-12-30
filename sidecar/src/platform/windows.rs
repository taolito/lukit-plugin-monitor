use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, MonitorFromWindow, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, TrackMouseEvent, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT,
    VK_CONTROL,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowExW, FindWindowW, GetCursorPos, GetSystemMetrics, GetWindowRect,
    LoadCursorW, LoadIconW, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage,
    UpdateLayeredWindow, CS_DBLCLKS, GWLP_HWNDPARENT, HCURSOR, HICON, HTCAPTION, HTCLIENT,
    HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION, MA_NOACTIVATE,
    MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PM_REMOVE, QS_ALLINPUT,
    SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    ULW_ALPHA, WINDOWPOS, WM_APP, WM_DESTROY, WM_EXITSIZEMOVE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NULL, WM_RBUTTONUP,
    WM_SETCURSOR, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::MonitorConfig;
use crate::platform::{ActionCallback, SharedRenderState, ShellAction};
use crate::renderer::{FluentRenderer, FLOATING_BALL_LOGICAL_SIZE};

const WM_TRAY_CALLBACK: u32 = WM_APP + 21;
const WM_APP_WAKE: u32 = WM_APP + 22;
const WM_MOUSEHOVER: u32 = 0x02A1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TRAY_UID: u32 = 0x4C4B_4D4E;
const HOVER_DWELL_MS: u32 = 360;

const CMD_OPEN_MAIN: u32 = 1001;
const CMD_OPEN_SETTINGS: u32 = 1002;
const CMD_TOGGLE_FLOATING: u32 = 1003;
const CMD_TOGGLE_TASKBAR: u32 = 1004;
const CMD_TOGGLE_LOCK: u32 = 1005;
const CMD_TOGGLE_CLICK_THROUGH: u32 = 1006;
const CMD_CYCLE_LAYOUT: u32 = 1007;
const CMD_RESET_TODAY: u32 = 1008;
const CMD_TOGGLE_EDGE_DOCK_BALL: u32 = 1009;
const CMD_TB_STANDARD: u32 = 1020;
const CMD_TB_NET_ONLY: u32 = 1021;
const CMD_TB_HORIZONTAL: u32 = 1022;
const CMD_NET_AUTO: u32 = 1100;
const CMD_NET_ALL: u32 = 1101;
const CMD_NET_BASE: u32 = 1110;

struct WinContext {
    shared: Arc<Mutex<SharedRenderState>>,
    on_action: ActionCallback,
    floating_hwnd: AtomicIsize,
    taskbar_hwnd: AtomicIsize,
    hover_hwnd: AtomicIsize,
    hover_anchor_hwnd: AtomicIsize,
    hover_dirty: AtomicBool,
    hover_tracking: AtomicBool,
    taskbar_created_msg: AtomicU32,
    taskbar_created_dirty: AtomicBool,
    menu_open: AtomicBool,
    tray_added: AtomicBool,
    /// 无锁缓存热路径配置，避免 WM_NCHITTEST / WM_LBUTTONDOWN 每次加 Mutex 锁
    click_through: AtomicBool,
    lock_position: AtomicBool,
    edge_dock_ball: AtomicBool,
    taskbar_custom: AtomicBool,
    cached_cursor: AtomicIsize,
    /// 0 = 正常悬浮窗，1 = 靠左边缘悬浮球，2 = 靠右边缘悬浮球
    dock_side: AtomicU8,
    floating_docked_flag: Arc<AtomicBool>,
    dock_dirty: AtomicBool,
    pending_float_pos: Mutex<Option<(i32, i32)>>,
    normal_float_w: AtomicI32,
    normal_float_h: AtomicI32,
}

static WIN_CTX: OnceLock<Arc<WinContext>> = OnceLock::new();
static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn wake() {
    let hwnd = WAKE_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn shell_tray_class() -> &'static [u16] {
    static W: OnceLock<Vec<u16>> = OnceLock::new();
    W.get_or_init(|| wide("Shell_TrayWnd"))
}

fn shell_sec_tray_class() -> &'static [u16] {
    static W: OnceLock<Vec<u16>> = OnceLock::new();
    W.get_or_init(|| wide("Shell_SecondaryTrayWnd"))
}

fn tray_notify_class() -> &'static [u16] {
    static W: OnceLock<Vec<u16>> = OnceLock::new();
    W.get_or_init(|| wide("TrayNotifyWnd"))
}

/// 复用每个分层窗口的离屏 GDI DC + DIBSection，尺寸不变时避免每帧内核分配与销毁
struct LayeredSurface {
    screen_dc: HDC,
    mem_dc: HDC,
    hbitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits_ptr: *mut u8,
    w: i32,
    h: i32,
}

impl LayeredSurface {
    fn new() -> Self {
        Self {
            screen_dc: null_mut(),
            mem_dc: null_mut(),
            hbitmap: null_mut(),
            old_obj: null_mut(),
            bits_ptr: null_mut(),
            w: 0,
            h: 0,
        }
    }

    unsafe fn ensure(&mut self, w: i32, h: i32) -> bool {
        if self.w == w && self.h == h && !self.hbitmap.is_null() && !self.bits_ptr.is_null() {
            return true;
        }
        self.release_bitmap();
        if self.screen_dc.is_null() {
            self.screen_dc = GetDC(null_mut());
            if self.screen_dc.is_null() {
                return false;
            }
        }
        if self.mem_dc.is_null() {
            self.mem_dc = CreateCompatibleDC(self.screen_dc);
            if self.mem_dc.is_null() {
                return false;
            }
        }

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h; // top-down DIB
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits_raw: *mut std::ffi::c_void = null_mut();
        let hbitmap = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_raw, null_mut(), 0);
        if hbitmap.is_null() || bits_raw.is_null() {
            if !hbitmap.is_null() {
                DeleteObject(hbitmap as _);
            }
            return false;
        }
        self.old_obj = SelectObject(self.mem_dc, hbitmap as _);
        self.hbitmap = hbitmap;
        self.bits_ptr = bits_raw as *mut u8;
        self.w = w;
        self.h = h;
        true
    }

    unsafe fn present(&mut self, hwnd: HWND, pixmap: &Pixmap, pos_opt: Option<(i32, i32)>) {
        let w = pixmap.width() as i32;
        let h = pixmap.height() as i32;
        if w <= 0 || h <= 0 || !self.ensure(w, h) {
            return;
        }
        let src = pixmap.data();
        let dst = std::slice::from_raw_parts_mut(self.bits_ptr, (w * h * 4) as usize);
        // 安全逐像素 RGBA -> BGRA 拷贝（避免 &[u8] 强转 *const u32 的对齐 UB）
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }

        let size = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let mut pt_dst_val = POINT { x: 0, y: 0 };
        let pt_dst_ptr = if let Some((px, py)) = pos_opt {
            pt_dst_val.x = px;
            pt_dst_val.y = py;
            &pt_dst_val as *const POINT
        } else {
            null()
        };

        UpdateLayeredWindow(
            hwnd,
            self.screen_dc,
            pt_dst_ptr,
            &size,
            self.mem_dc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );
    }

    unsafe fn release_bitmap(&mut self) {
        if !self.mem_dc.is_null() && !self.old_obj.is_null() {
            SelectObject(self.mem_dc, self.old_obj);
            self.old_obj = null_mut();
        }
        if !self.hbitmap.is_null() {
            DeleteObject(self.hbitmap as _);
            self.hbitmap = null_mut();
        }
        self.bits_ptr = null_mut();
        self.w = 0;
        self.h = 0;
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            self.release_bitmap();
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
                self.mem_dc = null_mut();
            }
            if !self.screen_dc.is_null() {
                ReleaseDC(null_mut(), self.screen_dc);
                self.screen_dc = null_mut();
            }
        }
    }
}

unsafe fn monitor_rects_from_hmonitor(hmon: HMONITOR) -> (RECT, RECT) {
    if !hmon.is_null() {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut mi) != 0 {
            return (mi.rcMonitor, mi.rcWork);
        }
    }
    let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
    let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
    let r = RECT {
        left: 0,
        top: 0,
        right: sw,
        bottom: sh,
    };
    (r, r)
}

unsafe fn get_monitor_rects(hwnd: HWND) -> (RECT, RECT) {
    monitor_rects_from_hmonitor(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))
}

unsafe fn get_monitor_rects_for_point(x: i32, y: i32) -> (RECT, RECT) {
    monitor_rects_from_hmonitor(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST))
}

fn compute_floating_placement(
    x: i32,
    y: i32,
    cur_w: i32,
    cur_h: i32,
    normal_w: i32,
    normal_h: i32,
    work_r: RECT,
    scale: f32,
    edge_dock_enabled: bool,
) -> (u8, i32, i32) {
    let snap_px = (22.0 * scale).round() as i32;
    let ball_px = (FLOATING_BALL_LOGICAL_SIZE * scale).round() as i32;
    let edge_pad = (4.0 * scale).round() as i32;

    if edge_dock_enabled {
        let min_by = work_r.top;
        let max_by = (work_r.bottom - ball_px).max(min_by);
        let by = (y + cur_h / 2 - ball_px / 2).clamp(min_by, max_by);
        if x <= work_r.left + snap_px {
            let bx = work_r.left + edge_pad;
            return (1, bx, by);
        }
        if x + cur_w >= work_r.right - snap_px {
            let bx = (work_r.right - ball_px - edge_pad).max(work_r.left);
            return (2, bx, by);
        }
    }

    let min_x = work_r.left;
    let max_x = (work_r.right - normal_w).max(min_x);
    let min_y = work_r.top;
    let max_y = (work_r.bottom - normal_h).max(min_y);
    (0, x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

fn set_dock_side(ctx: &WinContext, side: u8) {
    ctx.dock_side.store(side, Ordering::Release);
    ctx.floating_docked_flag
        .store(side != 0, Ordering::Release);
}

unsafe fn expand_from_dock(hwnd: HWND, ctx: &WinContext, request_redraw: bool) {
    let prev_dock = ctx.dock_side.swap(0, Ordering::AcqRel);
    if prev_dock == 0 {
        return;
    }
    ctx.floating_docked_flag.store(false, Ordering::Release);
    let mut r: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut r) == 0 {
        if request_redraw {
            ctx.dock_dirty.store(true, Ordering::Release);
        }
        return;
    }
    let (_, work_r) = get_monitor_rects(hwnd);
    let dpi = GetDpiForWindow(hwnd);
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    let nw = ctx
        .normal_float_w
        .load(Ordering::Acquire)
        .max((216.0 * scale).round() as i32);
    let nh = ctx
        .normal_float_h
        .load(Ordering::Acquire)
        .max((78.0 * scale).round() as i32);
    let pad = (12.0 * scale).round() as i32;
    let min_x = work_r.left + 4;
    let max_x = (work_r.right - nw - 4).max(min_x);
    let min_y = work_r.top + 4;
    let max_y = (work_r.bottom - nh - 4).max(min_y);

    let ex = if prev_dock == 1 {
        (work_r.left + pad).clamp(min_x, max_x)
    } else {
        (work_r.right - nw - pad).clamp(min_x, max_x)
    };
    let ey = ((r.top + r.bottom) / 2 - nh / 2).clamp(min_y, max_y);

    if let Ok(mut pending) = ctx.pending_float_pos.lock() {
        *pending = Some((ex, ey));
    }
    if request_redraw {
        ctx.dock_dirty.store(true, Ordering::Release);
    }
    (ctx.on_action)(ShellAction::SaveFloatingPosition(ex, ey));
}

unsafe fn find_taskbar_hwnd(prefer_secondary: bool) -> HWND {
    let primary_class = if prefer_secondary {
        shell_sec_tray_class()
    } else {
        shell_tray_class()
    };
    let mut tb_hwnd = FindWindowW(primary_class.as_ptr(), null());
    if tb_hwnd.is_null() && prefer_secondary {
        tb_hwnd = FindWindowW(shell_tray_class().as_ptr(), null());
    }
    tb_hwnd
}

struct TaskbarGeometryKey {
    tb_hwnd: isize,
    tb_rect: (i32, i32, i32, i32),
    notify_left: i32,
    dpi: u32,
    layout: String,
    position: String,
    offset_x: i32,
    custom_x: Option<i32>,
    custom_y: Option<i32>,
    slots: Vec<String>,
    labels: std::collections::HashMap<String, String>,
}

impl TaskbarGeometryKey {
    /// 命中路径零堆分配直接按引用比对配置字段
    fn matches(
        &self,
        tb_hwnd: isize,
        tb_rect: (i32, i32, i32, i32),
        notify_left: i32,
        dpi: u32,
        cfg: &MonitorConfig,
    ) -> bool {
        self.tb_hwnd == tb_hwnd
            && self.tb_rect == tb_rect
            && self.notify_left == notify_left
            && self.dpi == dpi
            && self.layout == cfg.taskbar_layout
            && self.position == cfg.taskbar_position
            && self.offset_x == cfg.taskbar_offset_x
            && self.custom_x == cfg.taskbar_x
            && self.custom_y == cfg.taskbar_y
            && self.slots == cfg.display_slots
            && self.labels == cfg.metric_labels
    }
}

struct CachedTaskbarRect {
    key: TaskbarGeometryKey,
    target: (HWND, i32, i32, f32, f32, f32),
}

unsafe fn find_taskbar_target_rect_cached(
    cfg: &MonitorConfig,
    renderer: &mut FluentRenderer,
    cache: &mut Option<CachedTaskbarRect>,
) -> Option<(HWND, i32, i32, f32, f32, f32)> {
    let tb_hwnd = find_taskbar_hwnd(cfg.taskbar_monitor == "secondary");
    if tb_hwnd.is_null() {
        *cache = None;
        return None;
    }

    let dpi = GetDpiForWindow(tb_hwnd);
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };

    let mut tb_rect: RECT = std::mem::zeroed();
    if GetWindowRect(tb_hwnd, &mut tb_rect) == 0 {
        *cache = None;
        return None;
    }

    let notify_left = if cfg.taskbar_position == "right" {
        let notify_hwnd = FindWindowExW(tb_hwnd, null_mut(), tray_notify_class().as_ptr(), null());
        if !notify_hwnd.is_null() {
            let mut nr: RECT = std::mem::zeroed();
            if GetWindowRect(notify_hwnd, &mut nr) != 0 {
                nr.left
            } else {
                0
            }
        } else {
            0
        }
    } else {
        0
    };

    let tb_tuple = (tb_rect.left, tb_rect.top, tb_rect.right, tb_rect.bottom);
    if let Some(ref c) = cache {
        if c.key.matches(tb_hwnd as isize, tb_tuple, notify_left, dpi, cfg) {
            return Some(c.target);
        }
    }

    let key = TaskbarGeometryKey {
        tb_hwnd: tb_hwnd as isize,
        tb_rect: tb_tuple,
        notify_left,
        dpi,
        layout: cfg.taskbar_layout.clone(),
        position: cfg.taskbar_position.clone(),
        offset_x: cfg.taskbar_offset_x,
        custom_x: cfg.taskbar_x,
        custom_y: cfg.taskbar_y,
        slots: cfg.display_slots.clone(),
        labels: cfg.metric_labels.clone(),
    };

    let tb_w = (tb_rect.right - tb_rect.left).max(1);
    let tb_h = (tb_rect.bottom - tb_rect.top).max(1);
    let logical_h = ((tb_h as f32 / scale) - 4.0).clamp(32.0, 46.0);
    let logical_w = renderer.measure_taskbar_logical_width(cfg, logical_h);
    let phys_w = (logical_w * scale).round() as i32;
    let phys_h = (logical_h * scale).round() as i32;
    let offset_phys = (cfg.taskbar_offset_x as f32 * scale).round() as i32;
    let default_y = tb_rect.top + ((tb_h - phys_h) / 2);

    let (x, y) = match cfg.taskbar_position.as_str() {
        "custom" => {
            let (mon_r, _) = monitor_rects_from_hmonitor(MonitorFromWindow(
                tb_hwnd,
                MONITOR_DEFAULTTONEAREST,
            ));
            let cx = cfg
                .taskbar_x
                .unwrap_or_else(|| tb_rect.left + (10.0 * scale).round() as i32)
                .clamp(mon_r.left, (mon_r.right - phys_w).max(mon_r.left));
            let cy = cfg
                .taskbar_y
                .unwrap_or(default_y)
                .clamp(mon_r.top, (mon_r.bottom - phys_h).max(mon_r.top));
            (cx, cy)
        }
        "right" => {
            let base_x = if notify_left > 0 {
                (notify_left - phys_w - (8.0 * scale).round() as i32).max(tb_rect.left + 6)
            } else {
                tb_rect.left + (tb_w - phys_w - (16.0 * scale).round() as i32).max(4)
            };
            (
                (base_x + offset_phys).clamp(tb_rect.left, (tb_rect.right - phys_w).max(tb_rect.left)),
                default_y,
            )
        }
        _ => {
            let base_x = tb_rect.left + (10.0 * scale).round() as i32;
            (
                (base_x + offset_phys).clamp(tb_rect.left, (tb_rect.right - phys_w).max(tb_rect.left)),
                default_y,
            )
        }
    };
    let target = (tb_hwnd, x, y, logical_w, logical_h, scale);
    *cache = Some(CachedTaskbarRect { key, target });
    Some(target)
}

unsafe fn show_native_context_menu(hwnd: HWND, ctx: &WinContext) {
    let (cfg, iface_names): (MonitorConfig, Vec<(String, String)>) = ctx
        .shared
        .lock()
        .map(|g| {
            let names = g
                .interfaces_snap
                .as_ref()
                .or(g.snapshot.as_ref())
                .map(|s| {
                    s.interfaces
                        .iter()
                        .take(16)
                        .map(|iface| {
                            let label = if iface.rx_bps.saturating_add(iface.tx_bps) > 0 {
                                format!(
                                    "{}  (↓{} ↑{})",
                                    iface.name,
                                    FluentRenderer::format_speed(iface.rx_bps, &g.config.speed_unit),
                                    FluentRenderer::format_speed(iface.tx_bps, &g.config.speed_unit)
                                )
                            } else {
                                iface.name.clone()
                            };
                            (iface.name.clone(), label)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (g.config.clone(), names)
        })
        .unwrap_or_else(|_| (MonitorConfig::default(), Vec::new()));

    let hmenu = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }

    let add_item = |menu: *mut std::ffi::c_void, id: u32, text: &str, checked: Option<bool>| {
        let w = wide(text);
        let mut flags = MF_STRING;
        if let Some(c) = checked {
            flags |= if c { MF_CHECKED } else { MF_UNCHECKED };
        }
        AppendMenuW(menu, flags, id as usize, w.as_ptr());
    };

    add_item(hmenu, CMD_OPEN_MAIN, "打开主面板", None);
    add_item(hmenu, CMD_OPEN_SETTINGS, "偏好设置", None);
    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

    let hnet = CreatePopupMenu();
    if !hnet.is_null() {
        add_item(hnet, CMD_NET_AUTO, "自动", Some(cfg.net_interface == "auto"));
        add_item(
            hnet,
            CMD_NET_ALL,
            "全部汇总",
            Some(cfg.net_interface == "all" || cfg.net_interface.is_empty()),
        );
        if !iface_names.is_empty() {
            AppendMenuW(hnet, MF_SEPARATOR, 0, null());
            for (idx, (raw_name, label)) in iface_names.iter().enumerate() {
                add_item(
                    hnet,
                    CMD_NET_BASE + idx as u32,
                    label,
                    Some(cfg.net_interface == *raw_name),
                );
            }
        }
        let sub_title = wide("网络连接");
        AppendMenuW(hmenu, MF_POPUP, hnet as usize, sub_title.as_ptr());
    }

    let htb = CreatePopupMenu();
    if !htb.is_null() {
        add_item(
            htb,
            CMD_TB_STANDARD,
            "双行标准",
            Some(cfg.taskbar_layout == "standard"),
        );
        add_item(
            htb,
            CMD_TB_NET_ONLY,
            "仅网速",
            Some(cfg.taskbar_layout == "net_only"),
        );
        add_item(
            htb,
            CMD_TB_HORIZONTAL,
            "单行横向",
            Some(cfg.taskbar_layout == "horizontal"),
        );
        let tb_title = wide("任务栏样式");
        AppendMenuW(hmenu, MF_POPUP, htb as usize, tb_title.as_ptr());
    }

    add_item(hmenu, CMD_CYCLE_LAYOUT, "切换悬浮窗布局", None);
    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    add_item(hmenu, CMD_TOGGLE_FLOATING, "桌面悬浮窗", Some(cfg.show_floating));
    add_item(hmenu, CMD_TOGGLE_TASKBAR, "任务栏监视条", Some(cfg.show_taskbar));
    add_item(hmenu, CMD_TOGGLE_LOCK, "锁定位置", Some(cfg.lock_position));
    add_item(hmenu, CMD_TOGGLE_EDGE_DOCK_BALL, "靠边缩为圆球", Some(cfg.edge_dock_ball));
    add_item(hmenu, CMD_TOGGLE_CLICK_THROUGH, "鼠标穿透", Some(cfg.click_through));
    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    add_item(hmenu, CMD_RESET_TODAY, "重置今日流量", None);

    ctx.menu_open.store(true, Ordering::Release);
    ctx.hover_anchor_hwnd.store(0, Ordering::Release);
    let hh = ctx.hover_hwnd.load(Ordering::Acquire);
    if hh != 0 {
        ShowWindow(hh as HWND, SW_HIDE);
    }

    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let selected = TrackPopupMenu(
        hmenu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    ) as u32;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(hmenu);
    let is_floating = ctx.floating_hwnd.load(Ordering::Acquire) == hwnd as isize;
    let keep_topmost = if is_floating {
        cfg.always_on_top
    } else {
        true
    };
    SetWindowPos(
        hwnd,
        if keep_topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        },
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
    );
    ctx.menu_open.store(false, Ordering::Release);

    let action = match selected {
        CMD_OPEN_MAIN => Some(ShellAction::OpenMain(Some("/overview".to_string()))),
        CMD_OPEN_SETTINGS => Some(ShellAction::OpenSettings),
        CMD_TOGGLE_FLOATING => Some(ShellAction::ToggleFloating),
        CMD_TOGGLE_TASKBAR => Some(ShellAction::ToggleTaskbar),
        CMD_TOGGLE_LOCK => Some(ShellAction::ToggleLock),
        CMD_TOGGLE_CLICK_THROUGH => Some(ShellAction::ToggleClickThrough),
        CMD_TOGGLE_EDGE_DOCK_BALL => Some(ShellAction::ToggleEdgeDockBall),
        CMD_CYCLE_LAYOUT => Some(ShellAction::CycleLayout),
        CMD_RESET_TODAY => Some(ShellAction::ResetTodayTraffic),
        CMD_TB_STANDARD => Some(ShellAction::SetTaskbarLayout("standard".to_string())),
        CMD_TB_NET_ONLY => Some(ShellAction::SetTaskbarLayout("net_only".to_string())),
        CMD_TB_HORIZONTAL => Some(ShellAction::SetTaskbarLayout("horizontal".to_string())),
        CMD_NET_AUTO => Some(ShellAction::SetNetInterface("auto".to_string())),
        CMD_NET_ALL => Some(ShellAction::SetNetInterface("all".to_string())),
        x if x >= CMD_NET_BASE => {
            let idx = (x - CMD_NET_BASE) as usize;
            iface_names
                .get(idx)
                .map(|(raw_name, _)| ShellAction::SetNetInterface(raw_name.clone()))
        }
        _ => None,
    };
    if let Some(act) = action {
        (ctx.on_action)(act);
    }
}

unsafe fn sync_tray_icon(
    hwnd: HWND,
    ctx: &WinContext,
    show: bool,
    tooltip: &str,
    hicon: HICON,
) {
    let already_added = ctx.tray_added.load(Ordering::Acquire);
    if !show {
        if already_added {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            ctx.tray_added.store(false, Ordering::Release);
        }
        return;
    }

    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    for (i, ch) in tooltip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = ch;
    }

    if !already_added {
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = hicon;
        if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
            ctx.tray_added.store(true, Ordering::Release);
        }
    } else {
        nid.uFlags = NIF_TIP;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(ctx) = WIN_CTX.get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };

    let is_floating = ctx.floating_hwnd.load(Ordering::Acquire) == hwnd as isize;
    let is_taskbar = ctx.taskbar_hwnd.load(Ordering::Acquire) == hwnd as isize;
    let tb_created = ctx.taskbar_created_msg.load(Ordering::Relaxed);
    if tb_created != 0 && msg == tb_created {
        ctx.taskbar_created_dirty.store(true, Ordering::Release);
        return 0;
    }

    match msg {
        WM_APP_WAKE => return 0,
        WM_MOUSEMOVE => {
            if is_taskbar
                && !ctx.menu_open.load(Ordering::Acquire)
                && !ctx.hover_tracking.swap(true, Ordering::AcqRel)
            {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_HOVER | TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: HOVER_DWELL_MS,
                };
                if TrackMouseEvent(&mut tme) == 0 {
                    ctx.hover_tracking.store(false, Ordering::Release);
                }
            }
        }
        WM_MOUSEHOVER => {
            if is_taskbar && !ctx.menu_open.load(Ordering::Acquire) {
                if ctx.hover_anchor_hwnd.swap(hwnd as isize, Ordering::AcqRel) != hwnd as isize {
                    ctx.hover_dirty.store(true, Ordering::Release);
                }
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            if is_taskbar {
                ctx.hover_tracking.store(false, Ordering::Release);
                if ctx.hover_anchor_hwnd.swap(0, Ordering::AcqRel) != 0 {
                    ctx.hover_dirty.store(true, Ordering::Release);
                }
            }
            return 0;
        }
        WM_NCHITTEST => {
            if is_floating && ctx.click_through.load(Ordering::Acquire) {
                let ctrl_down = (GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
                if !ctrl_down {
                    return HTTRANSPARENT as LRESULT;
                }
            }
            return HTCLIENT as LRESULT;
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_WINDOWPOSCHANGING => {
            if !is_floating && lparam != 0 {
                let wp = lparam as *mut WINDOWPOS;
                if ((*wp).flags & SWP_NOZORDER) == 0 {
                    (*wp).hwndInsertAfter = HWND_TOPMOST;
                }
            }
        }
        WM_SETCURSOR => {
            if (lparam as u32 & 0xFFFF) == HTCLIENT {
                let cursor = ctx.cached_cursor.load(Ordering::Acquire) as HCURSOR;
                if !cursor.is_null() {
                    SetCursor(cursor);
                    return 1;
                }
            }
        }
        WM_LBUTTONDOWN => {
            if is_taskbar {
                ctx.hover_tracking.store(false, Ordering::Release);
            }
            ctx.hover_anchor_hwnd.store(0, Ordering::Release);
            ctx.hover_dirty.store(true, Ordering::Release);
            let allow_drag = if is_floating {
                !ctx.lock_position.load(Ordering::Acquire)
            } else {
                ctx.taskbar_custom.load(Ordering::Acquire)
            };
            if allow_drag {
                ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
                return 0;
            }
        }
        WM_EXITSIZEMOVE => {
            let mut r: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut r) != 0 {
                if is_floating {
                    let edge_dock_enabled = ctx.edge_dock_ball.load(Ordering::Acquire);
                    let (_, work_r) = get_monitor_rects(hwnd);
                    let dpi = GetDpiForWindow(hwnd);
                    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
                    let cur_w = (r.right - r.left).max(1);
                    let cur_h = (r.bottom - r.top).max(1);
                    let nw = ctx
                        .normal_float_w
                        .load(Ordering::Acquire)
                        .max((216.0 * scale).round() as i32);
                    let nh = ctx
                        .normal_float_h
                        .load(Ordering::Acquire)
                        .max((78.0 * scale).round() as i32);

                    let prev_dock = ctx.dock_side.load(Ordering::Acquire);
                    let (next_dock, nx, ny) = compute_floating_placement(
                        r.left,
                        r.top,
                        cur_w,
                        cur_h,
                        nw,
                        nh,
                        work_r,
                        scale,
                        edge_dock_enabled,
                    );
                    set_dock_side(ctx, next_dock);
                    if next_dock != prev_dock || nx != r.left || ny != r.top {
                        if let Ok(mut pending) = ctx.pending_float_pos.lock() {
                            *pending = Some((nx, ny));
                        }
                        ctx.dock_dirty.store(true, Ordering::Release);
                    }
                    (ctx.on_action)(ShellAction::SaveFloatingPosition(nx, ny));
                } else {
                    (ctx.on_action)(ShellAction::SaveTaskbarPosition(r.left, r.top));
                }
            }
            return 0;
        }
        WM_LBUTTONDBLCLK => {
            (ctx.on_action)(ShellAction::OpenMain(Some("/overview".to_string())));
            return 0;
        }
        WM_RBUTTONUP => {
            if is_taskbar {
                ctx.hover_tracking.store(false, Ordering::Release);
            }
            ctx.hover_anchor_hwnd.store(0, Ordering::Release);
            ctx.hover_dirty.store(true, Ordering::Release);
            show_native_context_menu(hwnd, ctx);
            return 0;
        }
        WM_TRAY_CALLBACK => {
            let ev = (lparam as u32) & 0xFFFF;
            if ev == WM_RBUTTONUP {
                show_native_context_menu(hwnd, ctx);
            } else if ev == WM_LBUTTONDBLCLK {
                (ctx.on_action)(ShellAction::OpenMain(Some("/overview".to_string())));
            }
            return 0;
        }
        WM_DESTROY => {
            sync_tray_icon(hwnd, ctx, false, "", null_mut());
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn sync_ctx_flags(ctx: &WinContext, cfg: &MonitorConfig) {
    ctx.click_through.store(cfg.click_through, Ordering::Release);
    ctx.lock_position.store(cfg.lock_position, Ordering::Release);
    ctx.edge_dock_ball.store(cfg.edge_dock_ball, Ordering::Release);
    ctx.taskbar_custom
        .store(cfg.taskbar_position == "custom", Ordering::Release);
}

pub fn run_loop(
    shared: Arc<Mutex<SharedRenderState>>,
    shutdown: Arc<AtomicBool>,
    on_action: ActionCallback,
) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = GetModuleHandleW(null());
        let arrow_cursor = LoadCursorW(null_mut(), IDC_ARROW);
        let tray_hicon = LoadIconW(null_mut(), IDI_APPLICATION);
        let class_name = wide("LukitMonitorOverlayWnd");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: arrow_cursor,
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let hover_visible_flag = shared
            .lock()
            .ok()
            .map(|g| Arc::clone(&g.hover_visible))
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let floating_docked_flag = shared
            .lock()
            .ok()
            .map(|g| Arc::clone(&g.floating_docked))
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let tb_created_name = wide("TaskbarCreated");
        let tb_created_msg = RegisterWindowMessageW(tb_created_name.as_ptr());

        let ctx = Arc::new(WinContext {
            shared: Arc::clone(&shared),
            on_action,
            floating_hwnd: AtomicIsize::new(0),
            taskbar_hwnd: AtomicIsize::new(0),
            hover_hwnd: AtomicIsize::new(0),
            hover_anchor_hwnd: AtomicIsize::new(0),
            hover_dirty: AtomicBool::new(false),
            hover_tracking: AtomicBool::new(false),
            taskbar_created_msg: AtomicU32::new(tb_created_msg),
            taskbar_created_dirty: AtomicBool::new(false),
            menu_open: AtomicBool::new(false),
            tray_added: AtomicBool::new(false),
            click_through: AtomicBool::new(false),
            lock_position: AtomicBool::new(false),
            edge_dock_ball: AtomicBool::new(true),
            taskbar_custom: AtomicBool::new(false),
            cached_cursor: AtomicIsize::new(arrow_cursor as isize),
            dock_side: AtomicU8::new(0),
            floating_docked_flag,
            dock_dirty: AtomicBool::new(false),
            pending_float_pos: Mutex::new(None),
            normal_float_w: AtomicI32::new(216),
            normal_float_h: AtomicI32::new(78),
        });
        let _ = WIN_CTX.set(Arc::clone(&ctx));

        let ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(600);

        let (init_x, init_y) = shared
            .lock()
            .ok()
            .map(|g| {
                sync_ctx_flags(&ctx, &g.config);
                match (g.config.floating_x, g.config.floating_y) {
                    (Some(x), Some(y)) => (x, y),
                    _ => (screen_w - 240, screen_h - 150),
                }
            })
            .unwrap_or((screen_w - 240, screen_h - 150));

        let title_float = wide("Lukit Performance Monitor");
        let floating_hwnd = CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title_float.as_ptr(),
            WS_POPUP,
            init_x,
            init_y,
            216,
            78,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        let title_tb = wide("Lukit Performance Taskbar");
        let taskbar_hwnd = CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title_tb.as_ptr(),
            WS_POPUP,
            0,
            0,
            182,
            44,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        let title_hover = wide("Lukit Performance Hover Card");
        let hover_hwnd = CreateWindowExW(
            ex_style | WS_EX_TRANSPARENT,
            class_name.as_ptr(),
            title_hover.as_ptr(),
            WS_POPUP,
            0,
            0,
            276,
            224,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        ctx.floating_hwnd.store(floating_hwnd as isize, Ordering::Release);
        ctx.taskbar_hwnd.store(taskbar_hwnd as isize, Ordering::Release);
        ctx.hover_hwnd.store(hover_hwnd as isize, Ordering::Release);
        WAKE_HWND.store(floating_hwnd as isize, Ordering::Release);

        let mut renderer = FluentRenderer::new();
        let mut float_surf = LayeredSurface::new();
        let mut taskbar_surf = LayeredSurface::new();
        let mut hover_surf = LayeredSurface::new();
        let mut tb_cache: Option<CachedTaskbarRect> = None;
        let mut msg: MSG = std::mem::zeroed();
        let mut float_positioned = false;
        let mut floating_visible = false;
        let mut taskbar_visible = false;
        let mut hover_visible = false;
        let mut last_always_on_top: Option<bool> = None;
        let mut last_float_sig: Option<u64> = None;
        let mut last_float_dims: (i32, i32) = (0, 0);
        let mut last_tb_sig: Option<u64> = None;
        let mut last_tb_pos: (i32, i32) = (i32::MIN, i32::MIN);
        let mut last_hover_sig: Option<u64> = None;
        let mut last_tray_sig: Option<u64> = None;
        let mut last_show_tray = false;
        let mut hover_hidden_at: Option<Instant> = None;
        let mut bound_tb_owner: isize = 0;

        while !shutdown.load(Ordering::Acquire) {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == 0x0012 /* WM_QUIT */ {
                    shutdown.store(true, Ordering::Release);
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if shutdown.load(Ordering::Acquire) {
                break;
            }

            // Explorer 重启后（TaskbarCreated）交由常规分支统一重绑 owner、恢复置顶层级并重建托盘图标
            let tb_recreated = ctx.taskbar_created_dirty.swap(false, Ordering::AcqRel);
            if tb_recreated {
                bound_tb_owner = 0;
                tb_cache = None;
                last_tb_sig = None;
                last_tb_pos = (i32::MIN, i32::MIN);
                ctx.tray_added.store(false, Ordering::Release);
                last_show_tray = false;
                last_tray_sig = None;
            }

            let hover_trigger = ctx.hover_dirty.swap(false, Ordering::AcqRel);
            let dock_trigger = ctx.dock_dirty.swap(false, Ordering::AcqRel);
            let maybe_frame = shared.lock().ok().and_then(|mut guard| {
                let any_dirty = guard.float_dirty
                    || guard.taskbar_dirty
                    || guard.hover_dirty
                    || guard.force_reposition
                    || hover_trigger
                    || dock_trigger
                    || tb_recreated;
                if any_dirty {
                    let f_dirty =
                        guard.float_dirty || dock_trigger || guard.force_reposition || tb_recreated;
                    let t_dirty = guard.taskbar_dirty || guard.force_reposition || tb_recreated;
                    let h_dirty = guard.hover_dirty || hover_trigger || guard.force_reposition;
                    let force_repo = guard.force_reposition || tb_recreated;
                    guard.float_dirty = false;
                    guard.taskbar_dirty = false;
                    guard.hover_dirty = false;
                    guard.force_reposition = false;
                    guard.snapshot.clone().map(|s| {
                        (
                            s,
                            guard.traffic_summary,
                            guard.config.clone(),
                            guard.theme.clone(),
                            guard.fullscreen,
                            f_dirty,
                            t_dirty,
                            h_dirty,
                            force_repo,
                        )
                    })
                } else {
                    None
                }
            });

            if let Some((snap, traffic_summary, cfg, theme, fullscreen, f_dirty, t_dirty, h_dirty, force_repo)) = maybe_frame {
                if force_repo {
                    tb_cache = None;
                    last_float_sig = None;
                    last_tb_sig = None;
                    last_hover_sig = None;
                }
                sync_ctx_flags(&ctx, &cfg);
                let hide_all = cfg.hide_on_fullscreen && fullscreen;

                // 1. 桌面悬浮窗（仅在 float_dirty 时更新；命中渲染签名则跳过光栅化与 GDI 提交）
                if f_dirty && !floating_hwnd.is_null() {
                    if cfg.show_floating && !hide_all {
                        if !cfg.edge_dock_ball && ctx.dock_side.load(Ordering::Acquire) != 0 {
                            expand_from_dock(floating_hwnd, &ctx, false);
                        }
                        let dpi = GetDpiForWindow(floating_hwnd);
                        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };

                        if !floating_visible {
                            let (lw, lh) = renderer.measure_floating_logical_size(&cfg);
                            let nw = (lw * scale).round().max(32.0) as i32;
                            let nh = (lh * scale).round().max(24.0) as i32;
                            ctx.normal_float_w.store(nw, Ordering::Release);
                            ctx.normal_float_h.store(nh, Ordering::Release);

                            let (cur_x, cur_y, cur_w, cur_h) = if !float_positioned {
                                (
                                    cfg.floating_x.unwrap_or(init_x),
                                    cfg.floating_y.unwrap_or(init_y),
                                    nw,
                                    nh,
                                )
                            } else {
                                let mut r: RECT = std::mem::zeroed();
                                if GetWindowRect(floating_hwnd, &mut r) != 0 {
                                    (r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1))
                                } else {
                                    (
                                        cfg.floating_x.unwrap_or(init_x),
                                        cfg.floating_y.unwrap_or(init_y),
                                        nw,
                                        nh,
                                    )
                                }
                            };

                            let (_, work_r) =
                                get_monitor_rects_for_point(cur_x + cur_w / 2, cur_y + cur_h / 2);
                            let (next_dock, nx, ny) = compute_floating_placement(
                                cur_x,
                                cur_y,
                                cur_w,
                                cur_h,
                                nw,
                                nh,
                                work_r,
                                scale,
                                cfg.edge_dock_ball,
                            );
                            set_dock_side(&ctx, next_dock);
                            if let Ok(mut pending) = ctx.pending_float_pos.lock() {
                                *pending = None;
                            }
                            float_positioned = true;
                            let is_docked = next_dock != 0;
                            let sig = FluentRenderer::floating_render_sig(&snap, &cfg, &theme, scale, is_docked);
                            let pm = if is_docked {
                                renderer.render_floating_ball_into(&snap, &cfg, &theme, scale)
                            } else {
                                renderer.render_floating_into(&snap, &cfg, &theme, scale)
                            };
                            last_float_dims = (pm.width() as i32, pm.height() as i32);
                            last_float_sig = Some(sig);
                            float_surf.present(floating_hwnd, pm, Some((nx, ny)));
                            let z_insert = if cfg.always_on_top {
                                HWND_TOPMOST
                            } else {
                                HWND_NOTOPMOST
                            };
                            SetWindowPos(
                                floating_hwnd,
                                z_insert,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                            );
                            last_always_on_top = Some(cfg.always_on_top);
                            ShowWindow(floating_hwnd, SW_SHOWNOACTIVATE);
                            floating_visible = true;
                        } else {
                            let is_docked =
                                cfg.edge_dock_ball && ctx.dock_side.load(Ordering::Acquire) != 0;
                            let pending_pos = ctx
                                .pending_float_pos
                                .lock()
                                .ok()
                                .and_then(|mut g| g.take());
                            let sig = FluentRenderer::floating_render_sig(&snap, &cfg, &theme, scale, is_docked);
                            let need_redraw =
                                last_float_sig != Some(sig) || pending_pos.is_some() || force_repo;
                            if need_redraw {
                                let pm = if is_docked {
                                    let (lw, lh) = renderer.measure_floating_logical_size(&cfg);
                                    ctx.normal_float_w
                                        .store((lw * scale).round().max(32.0) as i32, Ordering::Release);
                                    ctx.normal_float_h
                                        .store((lh * scale).round().max(24.0) as i32, Ordering::Release);
                                    renderer.render_floating_ball_into(&snap, &cfg, &theme, scale)
                                } else {
                                    let p = renderer.render_floating_into(&snap, &cfg, &theme, scale);
                                    ctx.normal_float_w.store(p.width() as i32, Ordering::Release);
                                    ctx.normal_float_h.store(p.height() as i32, Ordering::Release);
                                    p
                                };
                                let pw = pm.width() as i32;
                                let ph = pm.height() as i32;
                                let dims_changed = (pw, ph) != last_float_dims;
                                let pos_opt = if let Some(pos) = pending_pos {
                                    float_positioned = true;
                                    Some(pos)
                                } else if dims_changed || force_repo {
                                    let mut r: RECT = std::mem::zeroed();
                                    if GetWindowRect(floating_hwnd, &mut r) != 0 {
                                        let (_, work_r) = get_monitor_rects(floating_hwnd);
                                        let cx = r
                                            .left
                                            .clamp(work_r.left, (work_r.right - pw).max(work_r.left));
                                        let cy = r
                                            .top
                                            .clamp(work_r.top, (work_r.bottom - ph).max(work_r.top));
                                        if cx != r.left || cy != r.top {
                                            Some((cx, cy))
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                last_float_dims = (pw, ph);
                                last_float_sig = Some(sig);
                                float_surf.present(floating_hwnd, pm, pos_opt);
                            }
                            if last_always_on_top != Some(cfg.always_on_top) {
                                let z_insert = if cfg.always_on_top {
                                    HWND_TOPMOST
                                } else {
                                    HWND_NOTOPMOST
                                };
                                SetWindowPos(
                                    floating_hwnd,
                                    z_insert,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                                );
                                last_always_on_top = Some(cfg.always_on_top);
                            }
                        }
                    } else if floating_visible {
                        ShowWindow(floating_hwnd, SW_HIDE);
                        floating_visible = false;
                        last_float_sig = None;
                    }
                }

                // 2. 任务栏监控条（缓存几何 + 命中签名跳过重绘）
                if t_dirty && !taskbar_hwnd.is_null() {
                    if cfg.show_taskbar && !hide_all {
                        if let Some((tb_hwnd, tx, ty, lw, lh, scale)) =
                            find_taskbar_target_rect_cached(&cfg, &mut renderer, &mut tb_cache)
                        {
                            let owner_changed = bound_tb_owner != tb_hwnd as isize;
                            if owner_changed {
                                SetWindowLongPtrW(taskbar_hwnd, GWLP_HWNDPARENT, tb_hwnd as isize);
                                bound_tb_owner = tb_hwnd as isize;
                            }
                            let sig = FluentRenderer::taskbar_render_sig(&snap, &cfg, &theme, lw, lh, scale);
                            let pos_changed = last_tb_pos != (tx, ty);
                            if !taskbar_visible || owner_changed || pos_changed || last_tb_sig != Some(sig) {
                                let pm = renderer
                                    .render_taskbar_strip_into(&snap, &cfg, &theme, lw, lh, scale);
                                let pos_arg = if !taskbar_visible || pos_changed || owner_changed {
                                    Some((tx, ty))
                                } else {
                                    None
                                };
                                taskbar_surf.present(taskbar_hwnd, pm, pos_arg);
                                last_tb_sig = Some(sig);
                                last_tb_pos = (tx, ty);
                            }
                            if !taskbar_visible || owner_changed {
                                SetWindowPos(
                                    taskbar_hwnd,
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                                );
                            }
                            if !taskbar_visible {
                                ShowWindow(taskbar_hwnd, SW_SHOWNOACTIVATE);
                                taskbar_visible = true;
                            }
                        }
                    } else if taskbar_visible {
                        ShowWindow(taskbar_hwnd, SW_HIDE);
                        taskbar_visible = false;
                        last_tb_sig = None;
                    }
                }

                // 3. 可选独立托盘图标（未启用时零开销，启用时按量化签名跳过无效 format! 与 Shell_NotifyIconW）
                if !floating_hwnd.is_null() && (f_dirty || t_dirty) {
                    if cfg.show_tray_icon {
                        let tray_sig = FluentRenderer::tray_tip_sig(&snap, &cfg);
                        if !last_show_tray || last_tray_sig != Some(tray_sig) {
                            let tip = format!(
                                "性能监视器\n↑ {}  ↓ {}\nCPU {:.0}%  MEM {:.0}%",
                                FluentRenderer::format_speed(snap.net_tx_bps, &cfg.speed_unit),
                                FluentRenderer::format_speed(snap.net_rx_bps, &cfg.speed_unit),
                                snap.cpu_usage,
                                snap.mem_usage,
                            );
                            sync_tray_icon(floating_hwnd, &ctx, true, &tip, tray_hicon);
                            last_tray_sig = Some(tray_sig);
                            last_show_tray = true;
                        }
                    } else if last_show_tray {
                        sync_tray_icon(floating_hwnd, &ctx, false, "", tray_hicon);
                        last_tray_sig = None;
                        last_show_tray = false;
                    }
                }

                // 4. 原生 Fluent 2 悬停详情弹卡（仅在 h_dirty 时更新；刚显现时唤醒采集线程补采 Top 3 进程）
                if h_dirty && !hover_hwnd.is_null() {
                    let hide_hover = hide_all || !cfg.show_taskbar;
                    if hide_hover {
                        ctx.hover_anchor_hwnd.store(0, Ordering::Release);
                        ctx.hover_tracking.store(false, Ordering::Release);
                    }
                    let anchor_raw = ctx.hover_anchor_hwnd.load(Ordering::Acquire);
                    if anchor_raw != 0 && !hide_hover {
                        let anchor_hwnd = anchor_raw as HWND;
                        let mut ar: RECT = std::mem::zeroed();
                        if GetWindowRect(anchor_hwnd, &mut ar) != 0 {
                            let dpi = GetDpiForWindow(anchor_hwnd);
                            let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
                            let sig = FluentRenderer::hover_render_sig(
                                &snap,
                                traffic_summary,
                                &cfg,
                                &theme,
                                scale,
                            );
                            if !hover_visible || force_repo || last_hover_sig != Some(sig) {
                                let pm = renderer.render_hover_card_into(
                                    &snap,
                                    traffic_summary,
                                    &cfg,
                                    &theme,
                                    scale,
                                );
                                let card_w = pm.width() as i32;
                                let card_h = pm.height() as i32;
                                let gap = (8.0 * scale).round() as i32;
                                let (mon_r, _work_r) = get_monitor_rects(anchor_hwnd);
                                let margin = (6.0 * scale).round() as i32;
                                let min_x = mon_r.left + margin;
                                let max_x = (mon_r.right - card_w - margin).max(min_x);
                                let min_y = mon_r.top + margin;
                                let max_y = (mon_r.bottom - card_h - margin).max(min_y);

                                let anchor_cx = (ar.left + ar.right) / 2;
                                let px = (anchor_cx - card_w / 2).clamp(min_x, max_x);
                                let py = if ar.top - card_h - gap >= min_y {
                                    ar.top - card_h - gap
                                } else {
                                    (ar.bottom + gap).clamp(min_y, max_y)
                                };

                                hover_surf.present(hover_hwnd, pm, Some((px, py)));
                                last_hover_sig = Some(sig);
                            }
                            if !hover_visible {
                                SetWindowPos(
                                    hover_hwnd,
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                                );
                                ShowWindow(hover_hwnd, SW_SHOWNOACTIVATE);
                                hover_visible = true;
                                hover_hidden_at = None;
                                hover_visible_flag.store(true, Ordering::Release);
                                (ctx.on_action)(ShellAction::HoverOpened);
                            }
                        }
                    } else if hover_visible {
                        ShowWindow(hover_hwnd, SW_HIDE);
                        hover_visible = false;
                        hover_hidden_at = Some(Instant::now());
                        last_hover_sig = None;
                        hover_visible_flag.store(false, Ordering::Release);
                    }
                }
            }

            // 悬停卡未显示且无中文标签时释放 ~18.8 MB 中文字体内存（兼容因中文标签加载后又切回英文的场景）
            if !hover_visible && renderer.has_cjk_loaded() {
                if let Some(hidden_since) = hover_hidden_at {
                    if hidden_since.elapsed().as_secs() >= 30 {
                        if let Ok(g) = shared.lock() {
                            renderer.release_cjk_if_idle(&g.config);
                        }
                        hover_hidden_at = None;
                    }
                } else {
                    hover_hidden_at = Some(Instant::now());
                }
            } else if hover_visible || !renderer.has_cjk_loaded() {
                hover_hidden_at = None;
            }

            let wait_ms = if !hover_visible && renderer.has_cjk_loaded() {
                if let Some(hidden_since) = hover_hidden_at {
                    let elapsed = hidden_since.elapsed().as_millis() as u64;
                    30_000u64.saturating_sub(elapsed).clamp(100, 5_000) as u32
                } else {
                    5_000
                }
            } else {
                5_000
            };
            let _ = MsgWaitForMultipleObjects(0, null(), 0, wait_ms, QS_ALLINPUT);
        }

        WAKE_HWND.store(0, Ordering::Release);
        if !floating_hwnd.is_null() {
            sync_tray_icon(floating_hwnd, &ctx, false, "", tray_hicon);
            DestroyWindow(floating_hwnd);
        }
        if !taskbar_hwnd.is_null() {
            DestroyWindow(taskbar_hwnd);
        }
        if !hover_hwnd.is_null() {
            DestroyWindow(hover_hwnd);
        }
    }
}
