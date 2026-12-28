use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, MonitorFromWindow, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_CONTROL};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowExW, FindWindowW, GetCursorPos, GetSystemMetrics, GetWindowRect,
    KillTimer, LoadCursorW, LoadIconW, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TrackPopupMenu, TranslateMessage, UpdateLayeredWindow, CS_DBLCLKS,
    GWLP_HWNDPARENT, HTCAPTION, HTCLIENT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW,
    IDI_APPLICATION, MA_NOACTIVATE, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    MSG,
    PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    ULW_ALPHA, WINDOWPOS, WM_APP, WM_DESTROY, WM_EXITSIZEMOVE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NULL, WM_RBUTTONUP, WM_SETCURSOR,
    WM_WINDOWPOSCHANGING, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::MonitorConfig;
use crate::platform::{ActionCallback, SharedRenderState, ShellAction};
use crate::renderer::{FluentRenderer, FLOATING_BALL_LOGICAL_SIZE};

const TIMER_RENDER: usize = 1;
const WM_TRAY_CALLBACK: u32 = WM_APP + 21;
const TRAY_UID: u32 = 0x4C4B_4D4E;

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
    #[allow(dead_code)]
    shutdown: Arc<AtomicBool>,
    on_action: ActionCallback,
    floating_hwnd: Mutex<isize>,
    taskbar_hwnd: Mutex<isize>,
    hover_hwnd: Mutex<isize>,
    hover_anchor_hwnd: AtomicIsize,
    hover_dirty: AtomicBool,
    menu_open: AtomicBool,
    tray_added: AtomicBool,
    /// 0 = 正常悬浮窗，1 = 靠左边缘悬浮球，2 = 靠右边缘悬浮球
    dock_side: AtomicU8,
    dock_dirty: AtomicBool,
    pending_float_pos: Mutex<Option<(i32, i32)>>,
    normal_float_w: AtomicI32,
    normal_float_h: AtomicI32,
}

static WIN_CTX: OnceLock<Arc<WinContext>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 获取指定窗口当前所在显示器的完整区域 (rcMonitor) 与工作区 (rcWork)，支持多屏及负坐标副屏
unsafe fn get_monitor_rects(hwnd: HWND) -> (RECT, RECT) {
    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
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

/// 根据屏幕坐标获取最近显示器的完整区域与工作区（用于首次显示或跨屏恢复防越界）
unsafe fn get_monitor_rects_for_point(x: i32, y: i32) -> (RECT, RECT) {
    let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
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

/// 统一计算桌面悬浮窗的贴边缩球与四边防越界对齐策略：
/// - 开启靠边缩球且贴近/超出左右边缘 -> 缩为圆形悬浮球并贴合左右边缘，上下不超出工作区
/// - 其余情况 -> 正常悬浮窗尺寸，严格对齐工作区四边，绝不超出屏幕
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
    let nx = x.clamp(min_x, max_x);
    let ny = y.clamp(min_y, max_y);
    (0, nx, ny)
}

/// 将靠边停靠的圆形悬浮球恢复为正常悬浮窗尺寸，并确保完整落在当前显示器工作区内
unsafe fn expand_from_dock(hwnd: HWND, ctx: &WinContext) {
    let prev_dock = ctx.dock_side.swap(0, Ordering::AcqRel);
    if prev_dock == 0 {
        return;
    }
    let mut r: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut r) == 0 {
        ctx.dock_dirty.store(true, Ordering::Release);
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
    ctx.dock_dirty.store(true, Ordering::Release);
    (ctx.on_action)(ShellAction::SaveFloatingPosition(ex, ey));
}

/// 将 tiny-skia 预乘 RGBA8888 Pixmap 通过 UpdateLayeredWindow 零闪烁提交至 Win32 分层窗口
unsafe fn present_pixmap_to_layered_window(
    hwnd: HWND,
    pixmap: &Pixmap,
    pos_opt: Option<(i32, i32)>,
) {
    let w = pixmap.width() as i32;
    let h = pixmap.height() as i32;
    if w <= 0 || h <= 0 {
        return;
    }

    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_null() {
        ReleaseDC(null_mut(), screen_dc);
        return;
    }

    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down DIB
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut std::ffi::c_void = null_mut();
    let hbitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, null_mut(), 0);
    if !hbitmap.is_null() && !bits_ptr.is_null() {
        let src = pixmap.data();
        let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);
        // RGBA -> BGRA (both premultiplied)
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }

        let old_obj = SelectObject(mem_dc, hbitmap as _);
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
            screen_dc,
            pt_dst_ptr,
            &size,
            mem_dc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );

        SelectObject(mem_dc, old_obj);
        DeleteObject(hbitmap as _);
    }

    DeleteDC(mem_dc);
    ReleaseDC(null_mut(), screen_dc);
}

unsafe fn find_taskbar_target_rect(cfg: &MonitorConfig, renderer: &FluentRenderer) -> Option<(HWND, i32, i32, f32, f32, f32)> {
    let class_name = if cfg.taskbar_monitor == "secondary" {
        wide("Shell_SecondaryTrayWnd")
    } else {
        wide("Shell_TrayWnd")
    };
    let mut tb_hwnd = FindWindowW(class_name.as_ptr(), null());
    if tb_hwnd.is_null() && cfg.taskbar_monitor == "secondary" {
        let primary = wide("Shell_TrayWnd");
        tb_hwnd = FindWindowW(primary.as_ptr(), null());
    }
    if tb_hwnd.is_null() {
        return None;
    }

    let dpi = GetDpiForWindow(tb_hwnd);
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };

    let mut tb_rect: RECT = std::mem::zeroed();
    if GetWindowRect(tb_hwnd, &mut tb_rect) == 0 {
        return None;
    }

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
            let cx = cfg
                .taskbar_x
                .unwrap_or_else(|| tb_rect.left + (10.0 * scale).round() as i32)
                .clamp(tb_rect.left, (tb_rect.right - phys_w).max(tb_rect.left));
            let cy = cfg.taskbar_y.unwrap_or(default_y);
            (cx, cy)
        }
        "right" => {
            let notify_class = wide("TrayNotifyWnd");
            let notify_hwnd = FindWindowExW(tb_hwnd, null_mut(), notify_class.as_ptr(), null());
            let base_x = if !notify_hwnd.is_null() {
                let mut nr: RECT = std::mem::zeroed();
                if GetWindowRect(notify_hwnd, &mut nr) != 0 {
                    (nr.left - phys_w - (8.0 * scale).round() as i32).max(tb_rect.left + 6)
                } else {
                    tb_rect.right - phys_w - (120.0 * scale).round() as i32
                }
            } else {
                tb_rect.left + (tb_w - phys_w - (16.0 * scale).round() as i32).max(4)
            };
            (
                (base_x + offset_phys).clamp(tb_rect.left, (tb_rect.right - phys_w).max(tb_rect.left)),
                default_y,
            )
        }
        _ => {
            // "left": 贴合任务栏最左侧
            let base_x = tb_rect.left + (10.0 * scale).round() as i32;
            (
                (base_x + offset_phys).clamp(tb_rect.left, (tb_rect.right - phys_w).max(tb_rect.left)),
                default_y,
            )
        }
    };
    Some((tb_hwnd, x, y, logical_w, logical_h, scale))
}

unsafe fn show_native_context_menu(hwnd: HWND, ctx: &WinContext) {
    let (cfg, iface_names): (MonitorConfig, Vec<(String, String)>) = ctx
        .shared
        .lock()
        .map(|g| {
            let names = g
                .snapshot
                .as_ref()
                .map(|s| {
                    s.interfaces
                        .iter()
                        .take(16)
                        .map(|iface| {
                            let label = if iface.rx_bps + iface.tx_bps > 0 {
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

    // 二级子菜单：选择网络连接
    let hnet = CreatePopupMenu();
    if !hnet.is_null() {
        add_item(
            hnet,
            CMD_NET_AUTO,
            "自动",
            Some(cfg.net_interface == "auto"),
        );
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

    // 二级子菜单：任务栏监视条样式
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
    add_item(
        hmenu,
        CMD_TOGGLE_CLICK_THROUGH,
        "鼠标穿透",
        Some(cfg.click_through),
    );
    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    add_item(hmenu, CMD_RESET_TODAY, "重置今日流量", None);

    ctx.menu_open.store(true, Ordering::Release);
    ctx.hover_anchor_hwnd.store(0, Ordering::Release);
    if let Ok(hh) = ctx.hover_hwnd.lock() {
        if *hh != 0 {
            ShowWindow(*hh as HWND, SW_HIDE);
        }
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
    // MSDN 标准修复：弹出菜单结束后发送 WM_NULL 清理线程菜单模态状态，并恢复窗口置顶避免被任务栏吞掉后续点击
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(hmenu);
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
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

unsafe fn sync_tray_icon(hwnd: HWND, ctx: &WinContext, show: bool, tooltip: &str) {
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
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_CALLBACK;
    nid.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);

    let tip_utf16: Vec<u16> = tooltip.encode_utf16().take(127).collect();
    for (i, ch) in tip_utf16.into_iter().enumerate() {
        nid.szTip[i] = ch;
    }

    if !already_added {
        if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
            ctx.tray_added.store(true, Ordering::Release);
        }
    } else {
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

    let is_floating = ctx
        .floating_hwnd
        .lock()
        .map(|h| *h == hwnd as isize)
        .unwrap_or(false);

    match msg {
        WM_NCHITTEST => {
            if is_floating {
                let click_through = ctx
                    .shared
                    .lock()
                    .map(|g| g.config.click_through)
                    .unwrap_or(false);
                if click_through {
                    // 按住 Ctrl 键时临时解除鼠标穿透，方便拖拽或右键操作
                    let ctrl_down = (GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
                    if !ctrl_down {
                        return HTTRANSPARENT as LRESULT;
                    }
                }
            }
            return HTCLIENT as LRESULT;
        }
        WM_MOUSEACTIVATE => {
            // 点击悬浮窗或任务栏监视条时不抢占焦点，避免触发 Shell_TrayWnd Z-order 重排闪烁
            return MA_NOACTIVATE as LRESULT;
        }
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
                SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
                return 1;
            }
        }
        WM_LBUTTONDOWN => {
            ctx.hover_anchor_hwnd.store(0, Ordering::Release);
            ctx.hover_dirty.store(true, Ordering::Release);
            if is_floating {
                let locked = ctx
                    .shared
                    .lock()
                    .map(|g| g.config.lock_position)
                    .unwrap_or(false);
                if !locked {
                    ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
                    return 0;
                }
            } else {
                let is_custom_tb = ctx
                    .shared
                    .lock()
                    .map(|g| g.config.taskbar_position == "custom")
                    .unwrap_or(false);
                if is_custom_tb {
                    ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
                    return 0;
                }
            }
        }
        WM_EXITSIZEMOVE => {
            let mut r: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut r) != 0 {
                if is_floating {
                    let edge_dock_enabled = ctx
                        .shared
                        .lock()
                        .map(|g| g.config.edge_dock_ball)
                        .unwrap_or(true);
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
                    ctx.dock_side.store(next_dock, Ordering::Release);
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
            sync_tray_icon(hwnd, ctx, false, "");
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn run_loop(
    shared: Arc<Mutex<SharedRenderState>>,
    #[allow(dead_code)]
    shutdown: Arc<AtomicBool>,
    on_action: ActionCallback,
) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = GetModuleHandleW(null());
        let class_name = wide("LukitMonitorOverlayWnd");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let ctx = Arc::new(WinContext {
            shared: Arc::clone(&shared),
            shutdown: Arc::clone(&shutdown),
            on_action,
            floating_hwnd: Mutex::new(0),
            taskbar_hwnd: Mutex::new(0),
            hover_hwnd: Mutex::new(0),
            hover_anchor_hwnd: AtomicIsize::new(0),
            hover_dirty: AtomicBool::new(false),
            menu_open: AtomicBool::new(false),
            tray_added: AtomicBool::new(false),
            dock_side: AtomicU8::new(0),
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
            .and_then(|g| match (g.config.floating_x, g.config.floating_y) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => None,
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

        if let Ok(mut g) = ctx.floating_hwnd.lock() {
            *g = floating_hwnd as isize;
        }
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
        if let Ok(mut g) = ctx.taskbar_hwnd.lock() {
            *g = taskbar_hwnd as isize;
        }
        if let Ok(mut g) = ctx.hover_hwnd.lock() {
            *g = hover_hwnd as isize;
        }

        if !floating_hwnd.is_null() {
            SetTimer(floating_hwnd, TIMER_RENDER, 120, None);
        }

        let renderer = FluentRenderer::new();
        let mut msg: MSG = std::mem::zeroed();
        let mut float_positioned = false;
        let mut floating_visible = false;
        let mut taskbar_visible = false;
        let mut hover_visible = false;
        let mut hover_candidate: isize = 0;
        let mut hover_dwell_ms: u32 = 0;
        let mut bound_tb_owner: isize = 0;
        let mut last_owner_check_tick: u32 = 0;

        while !shutdown.load(Ordering::Acquire) {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == 0x0012 /* WM_QUIT */ {
                    shutdown.store(true, Ordering::Release);
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            // 基于 GetCursorPos + GetWindowRect 的可靠悬停检测（不依赖易丢失 WM_MOUSELEAVE 的 TrackMouseEvent）
            {
                let mut cur_candidate: isize = 0;
                if !ctx.menu_open.load(Ordering::Acquire) {
                    let mut pt: POINT = std::mem::zeroed();
                    if GetCursorPos(&mut pt) != 0 {
                        if taskbar_visible && !taskbar_hwnd.is_null() {
                            let mut r: RECT = std::mem::zeroed();
                            if GetWindowRect(taskbar_hwnd, &mut r) != 0
                                && pt.x >= r.left
                                && pt.x <= r.right
                                && pt.y >= r.top
                                && pt.y <= r.bottom
                            {
                                cur_candidate = taskbar_hwnd as isize;
                            }
                        }
                        // 仅任务栏监视条悬停时展示详情弹卡，桌面悬浮窗悬停不弹窗
                    }
                }

                if cur_candidate != 0 {
                    if cur_candidate == hover_candidate {
                        hover_dwell_ms = hover_dwell_ms.saturating_add(60);
                    } else {
                        hover_candidate = cur_candidate;
                        hover_dwell_ms = 0;
                    }
                    if hover_dwell_ms >= 360
                        && ctx.hover_anchor_hwnd.load(Ordering::Acquire) != cur_candidate
                    {
                        ctx.hover_anchor_hwnd.store(cur_candidate, Ordering::Release);
                        ctx.hover_dirty.store(true, Ordering::Release);
                    }
                } else {
                    hover_candidate = 0;
                    hover_dwell_ms = 0;
                    if ctx.hover_anchor_hwnd.swap(0, Ordering::AcqRel) != 0 {
                        ctx.hover_dirty.store(true, Ordering::Release);
                    }
                }
            }

            let hover_trigger = ctx.hover_dirty.swap(false, Ordering::AcqRel);
            let dock_trigger = ctx.dock_dirty.swap(false, Ordering::AcqRel);
            let maybe_frame = {
                if let Ok(mut guard) = shared.lock() {
                    if guard.dirty || hover_trigger || dock_trigger {
                        let was_dirty = guard.dirty;
                        guard.dirty = false;
                        guard.snapshot.clone().map(|s| {
                            (
                                s,
                                guard.traffic.clone(),
                                guard.config.clone(),
                                guard.theme.clone(),
                                guard.fullscreen,
                                was_dirty,
                            )
                        })
                    } else {
                        None
                    }
                } else {
                    None
                }
            };

            if let Some((snap, traffic, cfg, theme, fullscreen, was_dirty)) = maybe_frame {
                let hide_all = cfg.hide_on_fullscreen && fullscreen;

                // 1. 桌面悬浮窗（贴边自动缩球 + 四边防越界自动对齐 + 打开时自动校正）
                if !floating_hwnd.is_null() {
                    if cfg.show_floating && !hide_all {
                        if !cfg.edge_dock_ball && ctx.dock_side.load(Ordering::Acquire) != 0 {
                            expand_from_dock(floating_hwnd, &ctx);
                        }
                        let dpi = GetDpiForWindow(floating_hwnd);
                        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };

                        let (pm, pos_opt) = if !floating_visible {
                            // 首次启动或重新开启桌面悬浮窗：若已位于边缘或超出屏幕，立即应用防越界对齐或缩为圆球
                            let normal_pm = renderer.render_floating(&snap, &cfg, &theme, scale);
                            let nw = normal_pm.width() as i32;
                            let nh = normal_pm.height() as i32;
                            ctx.normal_float_w.store(nw, Ordering::Release);
                            ctx.normal_float_h.store(nh, Ordering::Release);

                            let (cur_x, cur_y, cur_w, cur_h) = if !float_positioned {
                                let sx = cfg.floating_x.unwrap_or(init_x);
                                let sy = cfg.floating_y.unwrap_or(init_y);
                                (sx, sy, nw, nh)
                            } else {
                                let mut r: RECT = std::mem::zeroed();
                                if GetWindowRect(floating_hwnd, &mut r) != 0 {
                                    (r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1))
                                } else {
                                    (cfg.floating_x.unwrap_or(init_x), cfg.floating_y.unwrap_or(init_y), nw, nh)
                                }
                            };

                            let (_, work_r) = get_monitor_rects_for_point(cur_x + cur_w / 2, cur_y + cur_h / 2);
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
                            ctx.dock_side.store(next_dock, Ordering::Release);
                            if let Ok(mut pending) = ctx.pending_float_pos.lock() {
                                *pending = None;
                            }
                            float_positioned = true;
                            let final_pm = if next_dock != 0 {
                                renderer.render_floating_ball(&snap, &cfg, &theme, scale)
                            } else {
                                normal_pm
                            };
                            (final_pm, Some((nx, ny)))
                        } else {
                            let is_docked = cfg.edge_dock_ball && ctx.dock_side.load(Ordering::Acquire) != 0;
                            let pm = if is_docked {
                                renderer.render_floating_ball(&snap, &cfg, &theme, scale)
                            } else {
                                let p = renderer.render_floating(&snap, &cfg, &theme, scale);
                                ctx.normal_float_w.store(p.width() as i32, Ordering::Release);
                                ctx.normal_float_h.store(p.height() as i32, Ordering::Release);
                                p
                            };
                            let pending_pos = ctx
                                .pending_float_pos
                                .lock()
                                .ok()
                                .and_then(|mut g| g.take());
                            let pos_opt = if let Some(pos) = pending_pos {
                                float_positioned = true;
                                Some(pos)
                            } else {
                                // 布局切换或分辨率变化导致尺寸增大时，若超出屏幕边缘自动对齐回工作区内
                                let mut r: RECT = std::mem::zeroed();
                                if GetWindowRect(floating_hwnd, &mut r) != 0 {
                                    let (_, work_r) = get_monitor_rects(floating_hwnd);
                                    let pw = pm.width() as i32;
                                    let ph = pm.height() as i32;
                                    let cx = r.left.clamp(work_r.left, (work_r.right - pw).max(work_r.left));
                                    let cy = r.top.clamp(work_r.top, (work_r.bottom - ph).max(work_r.top));
                                    if cx != r.left || cy != r.top {
                                        Some((cx, cy))
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            };
                            (pm, pos_opt)
                        };
                        present_pixmap_to_layered_window(floating_hwnd, &pm, pos_opt);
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
                        if !floating_visible {
                            ShowWindow(floating_hwnd, SW_SHOWNOACTIVATE);
                            floating_visible = true;
                        }
                    } else if floating_visible {
                        ShowWindow(floating_hwnd, SW_HIDE);
                        floating_visible = false;
                    }
                }

                // 2. 任务栏监控条（将 Shell_TrayWnd 设为 Owner，点击任务栏同步置顶不闪烁）
                if !taskbar_hwnd.is_null() {
                    if cfg.show_taskbar && !hide_all {
                        if let Some((tb_hwnd, tx, ty, lw, lh, scale)) =
                            find_taskbar_target_rect(&cfg, &renderer)
                        {
                            let owner_changed = bound_tb_owner != tb_hwnd as isize;
                            if owner_changed {
                                SetWindowLongPtrW(taskbar_hwnd, GWLP_HWNDPARENT, tb_hwnd as isize);
                                bound_tb_owner = tb_hwnd as isize;
                            }
                            let pm = renderer.render_taskbar_strip(&snap, &cfg, &theme, lw, lh, scale);
                            present_pixmap_to_layered_window(taskbar_hwnd, &pm, Some((tx, ty)));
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
                    }
                }

                // 3. 可选独立托盘图标 + 动态数值 Tooltip
                if !floating_hwnd.is_null() {
                    let tip = format!(
                        "性能监视器\n↑ {}  ↓ {}\nCPU {:.0}%  MEM {:.0}%",
                        FluentRenderer::format_speed(snap.net_tx_bps, &cfg.speed_unit),
                        FluentRenderer::format_speed(snap.net_rx_bps, &cfg.speed_unit),
                        snap.cpu_usage,
                        snap.mem_usage,
                    );
                    if was_dirty {
                        sync_tray_icon(floating_hwnd, &ctx, cfg.show_tray_icon, &tip);
                    }
                }

                // 4. 原生 Fluent 2 悬停详情弹卡
                if !hover_hwnd.is_null() {
                    let anchor_raw = ctx.hover_anchor_hwnd.load(Ordering::Acquire);
                    if anchor_raw != 0 && !hide_all {
                        let anchor_hwnd = anchor_raw as HWND;
                        let mut ar: RECT = std::mem::zeroed();
                        if GetWindowRect(anchor_hwnd, &mut ar) != 0 {
                            let dpi = GetDpiForWindow(anchor_hwnd);
                            let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
                            let pm = renderer.render_hover_card(&snap, &traffic, &cfg, &theme, scale);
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

                            present_pixmap_to_layered_window(hover_hwnd, &pm, Some((px, py)));
                            if !hover_visible || hover_trigger {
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
                            }
                        }
                    } else if hover_visible {
                        ShowWindow(hover_hwnd, SW_HIDE);
                        hover_visible = false;
                    }
                }
            }

            // 低频检测 Explorer 重启（每 ~2s 检查一次 Shell_TrayWnd 句柄是否变化并自动重绑 Owner）
            last_owner_check_tick = last_owner_check_tick.wrapping_add(1);
            if last_owner_check_tick % 32 == 0 && !taskbar_hwnd.is_null() && taskbar_visible {
                let cfg_opt = shared.lock().ok().map(|g| g.config.clone());
                if let Some(cfg) = cfg_opt {
                    if let Some((tb_hwnd, _, _, _, _, _)) = find_taskbar_target_rect(&cfg, &renderer) {
                        if bound_tb_owner != tb_hwnd as isize {
                            SetWindowLongPtrW(taskbar_hwnd, GWLP_HWNDPARENT, tb_hwnd as isize);
                            bound_tb_owner = tb_hwnd as isize;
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
                    }
                }
            }

            std::thread::sleep(std::time::Duration::from_millis(60));
        }

        if !floating_hwnd.is_null() {
            KillTimer(floating_hwnd, TIMER_RENDER);
            sync_tray_icon(floating_hwnd, &ctx, false, "");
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
