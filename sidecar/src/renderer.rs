use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};

use fontdue::{Font, FontSettings};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

use crate::config::{MonitorConfig, RuntimeTheme};
use crate::metrics::MetricsSnapshot;

#[cfg(any(target_os = "windows", test))]
pub const FLOATING_BALL_LOGICAL_SIZE: f32 = 68.0;

const MAX_GLYPH_CACHE_ENTRIES: usize = 1024;
const CPU_WARN_THRESHOLD: f32 = 75.0;
const MEM_WARN_THRESHOLD: f32 = 80.0;
const GPU_WARN_THRESHOLD: f32 = 75.0;
const GPU_DANGER_THRESHOLD: f32 = 90.0;
const DISK_WARN_THRESHOLD: f32 = 80.0;
const DISK_DANGER_THRESHOLD: f32 = 90.0;
const TEMP_WARN_THRESHOLD: f32 = 75.0;

#[inline]
fn metric_severity(val: f32, warn_at: f32, danger_at: f32) -> u8 {
    if val >= danger_at {
        2
    } else if val >= warn_at {
        1
    } else {
        0
    }
}

#[inline]
fn severity_color(sev: u8, normal: Rgba8, pal: &ThemePalette) -> Rgba8 {
    match sev {
        2 => pal.danger,
        1 => pal.warn,
        _ => normal,
    }
}

/// 统一网速分档换算：(数值, 档位0..=3, 完整后缀, 紧凑后缀)
#[inline]
fn speed_unit_parts(bps: u64, unit: &str) -> (f64, u8, &'static str, &'static str) {
    if unit == "bits" {
        let bits = (bps as f64) * 8.0;
        if bits >= 1_000_000_000.0 {
            (bits / 1_000_000_000.0, 3, "Gb/s", "G")
        } else if bits >= 1_000_000.0 {
            (bits / 1_000_000.0, 2, "Mb/s", "M")
        } else if bits >= 1_000.0 {
            (bits / 1_000.0, 1, "Kb/s", "K")
        } else {
            (bits, 0, "b/s", "b")
        }
    } else {
        let b = bps as f64;
        if b >= 1_073_741_824.0 {
            (b / 1_073_741_824.0, 3, "GB/s", "G")
        } else if b >= 1_048_576.0 {
            (b / 1_048_576.0, 2, "MB/s", "M")
        } else if b >= 1_024.0 {
            (b / 1_024.0, 1, "KB/s", "K")
        } else {
            (b, 0, "B/s", "B")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FontSlot {
    Sans,
    Mono,
    Cjk,
}

struct CachedGlyph {
    width: usize,
    height: usize,
    xmin: i32,
    ymin: i32,
    advance_width: f32,
    last_used: u64,
    bitmap: Vec<u8>,
}

type Rgba8 = (u8, u8, u8, u8);

struct ThemePalette {
    bg: Color,
    sub_card: Color,
    border: Color,
    highlight: Color,
    divider: Color,
    track: Color,
    pill_bg: Color,
    text_primary: Rgba8,
    text_muted: Rgba8,
    up: Rgba8,
    down: Rgba8,
    warn: Rgba8,
    danger: Rgba8,
    is_light: bool,
}

impl ThemePalette {
    fn from_theme(theme: &RuntimeTheme, alpha: u8) -> Self {
        let is_light = theme.mode == "light";
        let default_up = if is_light {
            (11, 102, 195)
        } else {
            (104, 198, 248)
        };
        let (ar, ag, ab) = parse_hex_rgb(&theme.accent).unwrap_or(default_up);
        let up = (ar, ag, ab, 255);
        if is_light {
            Self {
                bg: Color::from_rgba8(244, 245, 247, alpha),
                sub_card: Color::from_rgba8(255, 255, 255, ((alpha as f32) * 0.72).round() as u8),
                border: Color::from_rgba8(15, 23, 42, 28),
                highlight: Color::from_rgba8(255, 255, 255, 200),
                divider: Color::from_rgba8(15, 23, 42, 22),
                track: Color::from_rgba8(15, 23, 42, 22),
                pill_bg: Color::from_rgba8(ar, ag, ab, 24),
                text_primary: (15, 23, 42, 250),
                text_muted: (100, 116, 139, 232),
                up,
                down: (5, 150, 105, 255),
                warn: (217, 119, 6, 255),
                danger: (220, 38, 38, 255),
                is_light: true,
            }
        } else {
            Self {
                bg: Color::from_rgba8(32, 33, 37, alpha),
                sub_card: Color::from_rgba8(255, 255, 255, 11),
                border: Color::from_rgba8(255, 255, 255, 28),
                highlight: Color::from_rgba8(255, 255, 255, 34),
                divider: Color::from_rgba8(255, 255, 255, 22),
                track: Color::from_rgba8(255, 255, 255, 24),
                pill_bg: Color::from_rgba8(ar, ag, ab, 30),
                text_primary: (243, 244, 246, 252),
                text_muted: (161, 168, 181, 225),
                up,
                down: (52, 211, 153, 255),
                warn: (251, 191, 36, 255),
                danger: (248, 113, 113, 255),
                is_light: false,
            }
        }
    }
}

enum SlotPrefix<'a> {
    ArrowUp,
    ArrowDown,
    Text(Cow<'a, str>),
}

struct ResolvedSlot<'a> {
    prefix: SlotPrefix<'a>,
    value: Cow<'a, str>,
    accent: Rgba8,
    ratio: Option<f32>,
}

fn default_slot_label(key: &str) -> &'static str {
    match key {
        "cpu" => "CPU",
        "mem" => "MEM",
        "gpu" => "GPU",
        "disk_usage" => "DSK",
        "disk_io" => "IO",
        "cpu_temp" => "TMP",
        _ => "",
    }
}

fn slot_key(config: &MonitorConfig, idx: usize) -> &str {
    const FALLBACK: [&str; 4] = ["net_up", "net_down", "cpu", "mem"];
    config
        .display_slots
        .get(idx)
        .map(|s| s.as_str())
        .unwrap_or(FALLBACK[idx.min(3)])
}

fn ensure_pixmap(slot: &mut Option<Pixmap>, pw: u32, ph: u32) -> &mut Pixmap {
    let need_alloc = slot
        .as_ref()
        .map(|p| p.width() != pw || p.height() != ph)
        .unwrap_or(true);
    if need_alloc {
        let next = Pixmap::new(pw.max(1), ph.max(1)).unwrap_or_else(|| Pixmap::new(1, 1).unwrap());
        *slot = Some(next);
    } else if let Some(ref mut pm) = slot {
        pm.fill(Color::TRANSPARENT);
    }
    slot.as_mut().unwrap()
}

pub struct FluentRenderer {
    font: Option<Font>,
    mono_font: Option<Font>,
    cjk_font: Option<Font>,
    cjk_loaded: bool,
    char_slot_cache: HashMap<(bool, char), Option<FontSlot>>,
    glyph_cache: HashMap<(FontSlot, char, u16), CachedGlyph>,
    glyph_seq: u64,
    float_pm: Option<Pixmap>,
    #[cfg(any(target_os = "windows", test))]
    ball_pm: Option<Pixmap>,
    #[cfg(any(target_os = "windows", test))]
    taskbar_pm: Option<Pixmap>,
    #[cfg(any(target_os = "windows", test))]
    hover_pm: Option<Pixmap>,
}

impl FluentRenderer {
    pub fn new() -> Self {
        let font = load_first_font(&[
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ]);
        let mono_font = load_first_font(&[
            "C:\\Windows\\Fonts\\CascadiaMono.ttf",
            "C:\\Windows\\Fonts\\consola.ttf",
            "C:\\Windows\\Fonts\\lucon.ttf",
            "/System/Library/Fonts/SFNSMono.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ]);
        // 中文字体（如 msyh.ttc 约 18.8 MB）按需懒加载，默认常驻不占用额外 ~19 MB 内存
        Self {
            font,
            mono_font,
            cjk_font: None,
            cjk_loaded: false,
            char_slot_cache: HashMap::with_capacity(128),
            glyph_cache: HashMap::with_capacity(256),
            glyph_seq: 0,
            float_pm: None,
            #[cfg(any(target_os = "windows", test))]
            ball_pm: None,
            #[cfg(any(target_os = "windows", test))]
            taskbar_pm: None,
            #[cfg(any(target_os = "windows", test))]
            hover_pm: None,
        }
    }

    fn ensure_cjk_loaded(&mut self) {
        if self.cjk_loaded {
            return;
        }
        self.cjk_loaded = true;
        self.cjk_font = load_first_font(&[
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\msyh.ttf",
            "C:\\Windows\\Fonts\\simhei.ttf",
            "/System/Library/Fonts/PingFang.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        ]);
    }

    fn has_any_font(&self) -> bool {
        self.font.is_some() || self.mono_font.is_some() || self.cjk_font.is_some()
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn has_cjk_loaded(&self) -> bool {
        self.cjk_font.is_some()
    }

    /// 悬停卡空闲关闭后，若当前配置的展示标签均无非 ASCII 字符，则释放 ~18.8 MB 的 CJK 字体内存
    #[cfg(any(target_os = "windows", test))]
    pub fn release_cjk_if_idle(&mut self, config: &MonitorConfig) {
        if self.cjk_font.is_none() {
            return;
        }
        let needs_cjk = config.display_slots.iter().any(|k| {
            config
                .metric_labels
                .get(k)
                .map(|v| !v.is_ascii())
                .unwrap_or(false)
        });
        if needs_cjk {
            return;
        }
        self.cjk_font = None;
        self.cjk_loaded = false;
        self.char_slot_cache.retain(|_, slot| *slot != Some(FontSlot::Cjk));
        self.glyph_cache.retain(|(slot, _, _), _| *slot != FontSlot::Cjk);
    }

    pub fn format_bytes(bytes: u64) -> String {
        let b = bytes as f64;
        if b >= 1_099_511_627_776.0 {
            format!("{:.2} TB", b / 1_099_511_627_776.0)
        } else if b >= 1_073_741_824.0 {
            format!("{:.2} GB", b / 1_073_741_824.0)
        } else if b >= 1_048_576.0 {
            format!("{:.1} MB", b / 1_048_576.0)
        } else if b >= 1_024.0 {
            format!("{:.0} KB", b / 1_024.0)
        } else {
            format!("{bytes} B")
        }
    }

    /// 统一前后端网速格式：基础单位整数，>=100 取 0 位小数，>=10 取 1 位，<10 取 2 位
    pub fn format_speed(bps: u64, unit: &str) -> String {
        let (val, tier, suffix, _) = speed_unit_parts(bps, unit);
        if tier == 0 || val >= 100.0 {
            format!("{val:.0} {suffix}")
        } else if val >= 10.0 {
            format!("{val:.1} {suffix}")
        } else {
            format!("{val:.2} {suffix}")
        }
    }

    /// 悬浮球极简网速格式化（去掉 /s 与空格，控制在 2–5 字符以内）
    #[cfg(any(target_os = "windows", test))]
    pub fn format_speed_compact(bps: u64, unit: &str) -> String {
        let (val, tier, _, suffix) = speed_unit_parts(bps, unit);
        if tier == 0 || val >= 10.0 {
            format!("{val:.0}{suffix}")
        } else {
            format!("{val:.1}{suffix}")
        }
    }

    fn resolve_slot<'a>(
        key: &str,
        snap: &MetricsSnapshot,
        config: &'a MonitorConfig,
        pal: &ThemePalette,
        prefer_neutral_text: bool,
    ) -> ResolvedSlot<'a> {
        let custom = config
            .metric_labels
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());

        let prefix = match key {
            "net_up" => match custom {
                Some(t) => SlotPrefix::Text(Cow::Borrowed(t)),
                None => SlotPrefix::ArrowUp,
            },
            "net_down" => match custom {
                Some(t) => SlotPrefix::Text(Cow::Borrowed(t)),
                None => SlotPrefix::ArrowDown,
            },
            _ => SlotPrefix::Text(Cow::Borrowed(custom.unwrap_or_else(|| default_slot_label(key)))),
        };

        let base_up = if prefer_neutral_text {
            pal.text_primary
        } else {
            pal.up
        };
        let base_down = if prefer_neutral_text {
            pal.text_primary
        } else {
            pal.down
        };

        match key {
            "net_up" => ResolvedSlot {
                prefix,
                value: Cow::Owned(Self::format_speed(snap.net_tx_bps, &config.speed_unit)),
                accent: pal.text_primary,
                ratio: None,
            },
            "net_down" => ResolvedSlot {
                prefix,
                value: Cow::Owned(Self::format_speed(snap.net_rx_bps, &config.speed_unit)),
                accent: pal.text_primary,
                ratio: None,
            },
            "cpu" => {
                let pct = snap.cpu_usage.round() as u32;
                let sev = metric_severity(snap.cpu_usage, CPU_WARN_THRESHOLD, config.cpu_alert_threshold);
                ResolvedSlot {
                    prefix,
                    value: Cow::Owned(format!("{pct}%")),
                    accent: severity_color(sev, base_up, pal),
                    ratio: Some((snap.cpu_usage / 100.0).clamp(0.0, 1.0)),
                }
            }
            "mem" => {
                let pct = snap.mem_usage.round() as u32;
                let sev = metric_severity(snap.mem_usage, MEM_WARN_THRESHOLD, config.mem_alert_threshold);
                ResolvedSlot {
                    prefix,
                    value: Cow::Owned(format!("{pct}%")),
                    accent: severity_color(sev, base_down, pal),
                    ratio: Some((snap.mem_usage / 100.0).clamp(0.0, 1.0)),
                }
            }
            "gpu" => {
                let (val, accent, ratio) = if let Some(g) = snap.gpu_usage {
                    let pct = g.round() as u32;
                    let sev = metric_severity(g, GPU_WARN_THRESHOLD, GPU_DANGER_THRESHOLD);
                    (
                        Cow::Owned(format!("{pct}%")),
                        severity_color(sev, base_up, pal),
                        Some((g / 100.0).clamp(0.0, 1.0)),
                    )
                } else {
                    (Cow::Borrowed("--%"), pal.text_primary, Some(0.0))
                };
                ResolvedSlot {
                    prefix,
                    value: val,
                    accent,
                    ratio,
                }
            }
            "disk_usage" => {
                let pct_f = if snap.disk_total_bytes > 0 {
                    ((snap.disk_used_bytes as f64 / snap.disk_total_bytes as f64) * 100.0) as f32
                } else {
                    0.0
                };
                let pct = pct_f.round() as u32;
                let sev = metric_severity(pct_f, DISK_WARN_THRESHOLD, DISK_DANGER_THRESHOLD);
                ResolvedSlot {
                    prefix,
                    value: Cow::Owned(format!("{pct}%")),
                    accent: severity_color(sev, base_down, pal),
                    ratio: Some((pct_f / 100.0).clamp(0.0, 1.0)),
                }
            }
            "disk_io" => {
                let total_bps = snap.disk_read_bps.saturating_add(snap.disk_write_bps);
                ResolvedSlot {
                    prefix,
                    value: Cow::Owned(Self::format_speed(total_bps, "bytes")),
                    accent: pal.text_primary,
                    ratio: None,
                }
            }
            "cpu_temp" => {
                let (val, accent, ratio) = if let Some(t) = snap.cpu_temp_c {
                    let sev = metric_severity(t, TEMP_WARN_THRESHOLD, config.temp_alert_threshold);
                    (
                        Cow::Owned(format!("{:.0}°C", t)),
                        severity_color(sev, base_up, pal),
                        Some((t / 100.0).clamp(0.0, 1.0)),
                    )
                } else {
                    (Cow::Borrowed("--°C"), pal.text_primary, None)
                };
                ResolvedSlot {
                    prefix,
                    value: val,
                    accent,
                    ratio,
                }
            }
            _ => ResolvedSlot {
                prefix,
                value: Cow::Borrowed("--"),
                accent: pal.text_primary,
                ratio: None,
            },
        }
    }

    fn is_wide_value_metric(key: &str) -> bool {
        matches!(key, "net_up" | "net_down" | "disk_io")
    }

    fn slot_prefix_width_for_config(
        &mut self,
        config: &MonitorConfig,
        idx: usize,
        label_fs: f32,
        arrow_r: f32,
    ) -> f32 {
        let k = slot_key(config, idx);
        let custom = config
            .metric_labels
            .get(k)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        match (k, custom) {
            ("net_up" | "net_down", None) => arrow_r * 2.0 + 1.5,
            (_, Some(t)) => self.measure_text(t, label_fs, false),
            (_, None) => self.measure_text(default_slot_label(k), label_fs, false),
        }
    }

    fn measure_prefix_px(&mut self, prefix: &SlotPrefix, label_fs: f32, arrow_r: f32, s: f32) -> f32 {
        match prefix {
            SlotPrefix::ArrowUp | SlotPrefix::ArrowDown => arrow_r * 2.0 + 1.5 * s,
            SlotPrefix::Text(t) => self.measure_text(t, label_fs, false),
        }
    }

    fn draw_prefix(
        &mut self,
        pixmap: &mut Pixmap,
        prefix: &SlotPrefix,
        x: f32,
        cy: f32,
        label_fs: f32,
        arrow_r: f32,
        arrow_w: f32,
        pal: &ThemePalette,
    ) {
        match prefix {
            SlotPrefix::ArrowUp => {
                draw_arrow_up(pixmap, x + arrow_r, cy, arrow_r, rgba_to_color(pal.up), arrow_w);
            }
            SlotPrefix::ArrowDown => {
                draw_arrow_down(pixmap, x + arrow_r, cy, arrow_r, rgba_to_color(pal.down), arrow_w);
            }
            SlotPrefix::Text(t) => {
                self.draw_text(pixmap, t, x, cy - label_fs * 0.46, label_fs, pal.text_muted, false);
            }
        }
    }

    fn draw_horizontal_slots(
        &mut self,
        pixmap: &mut Pixmap,
        slots: [&ResolvedSlot; 4],
        config: &MonitorConfig,
        pal: &ThemePalette,
        start_x: f32,
        cy: f32,
        fs: f32,
        label_fs: f32,
        div_half: f32,
        s: f32,
    ) {
        let ty = cy - fs * 0.46;
        let ar = label_fs * 0.30;
        let aw = 1.35 * s;
        let mut x = start_x;
        for (idx, slot) in slots.iter().enumerate() {
            if idx == 2 {
                draw_vline(pixmap, x, cy - div_half, cy + div_half, pal.divider, 1.0 * s);
                x += 10.0 * s;
            }
            let pw = self.measure_prefix_px(&slot.prefix, label_fs, ar, s);
            self.draw_prefix(pixmap, &slot.prefix, x, cy, label_fs, ar, aw, pal);
            let vx = x + pw + 5.0 * s;
            self.draw_text(pixmap, &slot.value, vx, ty, fs, slot.accent, true);
            let vw = if Self::is_wide_value_metric(slot_key(config, idx)) {
                70.0 * s
            } else {
                34.0 * s
            };
            x = vx + vw + 10.0 * s;
        }
    }

    fn measure_taskbar_logical_width_for(
        &mut self,
        config: &MonitorConfig,
        layout_mode: &str,
        logical_h: f32,
    ) -> f32 {
        let label_fs = if layout_mode == "horizontal" {
            (logical_h * 0.27).clamp(10.4, 11.8)
        } else {
            (logical_h * 0.28).clamp(10.6, 12.4)
        };
        let arrow_r = label_fs * 0.30;
        let val_w = |idx: usize| -> f32 {
            if Self::is_wide_value_metric(slot_key(config, idx)) {
                if layout_mode == "horizontal" {
                    70.0
                } else {
                    72.0
                }
            } else {
                34.0
            }
        };

        let p0 = self.slot_prefix_width_for_config(config, 0, label_fs, arrow_r);
        let p1 = self.slot_prefix_width_for_config(config, 1, label_fs, arrow_r);
        let p2 = self.slot_prefix_width_for_config(config, 2, label_fs, arrow_r);
        let p3 = self.slot_prefix_width_for_config(config, 3, label_fs, arrow_r);

        let left_col = (p0.max(p1) + 5.5 + val_w(0).max(val_w(1))).max(80.0);
        let right_col = (p2.max(p3) + 8.0 + val_w(2).max(val_w(3))).max(66.0);

        match layout_mode {
            "net_only" => (8.5 + left_col + 8.5).clamp(96.0, 170.0),
            "horizontal" => {
                // 与 draw_horizontal_slots 保持严格一致：start 10 + s0 + 10 + s1 + (10+10) + s2 + 10 + s3 + 10
                let s0 = p0 + 5.0 + val_w(0);
                let s1 = p1 + 5.0 + val_w(1);
                let s2 = p2 + 5.0 + val_w(2);
                let s3 = p3 + 5.0 + val_w(3);
                (10.0 + s0 + 10.0 + s1 + 20.0 + s2 + 10.0 + s3 + 10.0).clamp(280.0, 460.0)
            }
            _ => (8.5 + left_col + 18.0 + right_col + 8.5).clamp(168.0, 268.0),
        }
    }

    /// 根据当前任务栏布局与自定义前缀文字，动态计算最紧凑且不裁切的逻辑宽度
    #[cfg(any(target_os = "windows", test))]
    pub fn measure_taskbar_logical_width(&mut self, config: &MonitorConfig, logical_h: f32) -> f32 {
        self.measure_taskbar_logical_width_for(config, &config.taskbar_layout, logical_h)
    }

    /// 预计算桌面悬浮窗物理像素尺寸（用于首次显示贴边判定，避免渲染正常窗后又丢弃重画圆球）
    pub fn measure_floating_logical_size(&mut self, config: &MonitorConfig) -> (f32, f32) {
        match config.floating_layout.as_str() {
            "horizontal" => {
                let w = self.measure_taskbar_logical_width_for(config, "horizontal", 42.0);
                ((w + 10.0).clamp(320.0, 460.0), 42.0)
            }
            "detailed" => (256.0, 146.0),
            _ => {
                let label_fs = 11.6f32;
                let arrow_r = label_fs * 0.30;
                let p0 = self.slot_prefix_width_for_config(config, 0, label_fs, arrow_r);
                let p1 = self.slot_prefix_width_for_config(config, 1, label_fs, arrow_r);
                let p2 = self.slot_prefix_width_for_config(config, 2, label_fs, arrow_r);
                let p3 = self.slot_prefix_width_for_config(config, 3, label_fs, arrow_r);
                let left_vw = if Self::is_wide_value_metric(slot_key(config, 0))
                    || Self::is_wide_value_metric(slot_key(config, 1))
                {
                    72.0
                } else {
                    38.0
                };
                let right_vw = if Self::is_wide_value_metric(slot_key(config, 2))
                    || Self::is_wide_value_metric(slot_key(config, 3))
                {
                    72.0
                } else {
                    38.0
                };
                let left_col = (p0.max(p1) + 6.0 + left_vw).max(80.0);
                let right_col = (p2.max(p3) + 12.0 + right_vw).max(90.0);
                ((12.0 + left_col + 20.0 + right_col + 12.0).clamp(210.0, 310.0), 78.0)
            }
        }
    }

    pub fn render_floating_into(
        &mut self,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> &Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let (logical_w, logical_h) = self.measure_floating_logical_size(config);
        let pw = (logical_w * s).round().max(32.0) as u32;
        let ph = (logical_h * s).round().max(24.0) as u32;
        let mut pixmap = self.float_pm.take();
        let pm = ensure_pixmap(&mut pixmap, pw, ph);

        let alpha = (config.opacity.clamp(0.35, 1.0) * 255.0).round() as u8;
        let pal = ThemePalette::from_theme(theme, alpha);

        let radius = if config.floating_layout == "horizontal" {
            10.0 * s
        } else {
            12.0 * s
        };

        draw_rounded_rect(
            pm,
            1.0 * s,
            1.0 * s,
            (logical_w - 2.0) * s,
            (logical_h - 2.0) * s,
            radius,
            pal.bg,
            Some((pal.border, 1.0 * s)),
        );
        draw_hline(
            pm,
            radius,
            2.0 * s,
            (logical_w * s) - radius,
            pal.highlight,
            1.0 * s,
        );

        let s0 = Self::resolve_slot(slot_key(config, 0), snap, config, &pal, false);
        let s1 = Self::resolve_slot(slot_key(config, 1), snap, config, &pal, false);
        let s2 = Self::resolve_slot(slot_key(config, 2), snap, config, &pal, false);
        let s3 = Self::resolve_slot(slot_key(config, 3), snap, config, &pal, false);

        match config.floating_layout.as_str() {
            "horizontal" => {
                self.draw_horizontal_slots(
                    pm,
                    [&s0, &s1, &s2, &s3],
                    config,
                    &pal,
                    12.0 * s,
                    (logical_h * 0.5) * s,
                    12.6 * s,
                    11.4 * s,
                    11.0 * s,
                    s,
                );
            }
            "detailed" => {
                let fs = 12.8 * s;
                let label_fs = 11.4 * s;
                let ar = label_fs * 0.30;
                let aw = 1.35 * s;

                let pill_cy = 25.0 * s;
                let pill_ty = pill_cy - fs * 0.46;
                for (slot, bx) in [(&s0, 10.0 * s), (&s1, 132.0 * s)] {
                    draw_rounded_rect(
                        pm,
                        bx,
                        10.0 * s,
                        114.0 * s,
                        30.0 * s,
                        8.0 * s,
                        pal.sub_card,
                        Some((pal.divider, 1.0 * s)),
                    );
                    let pw = self.measure_prefix_px(&slot.prefix, label_fs, ar, s);
                    self.draw_prefix(pm, &slot.prefix, bx + 9.0 * s, pill_cy, label_fs, ar, aw, &pal);
                    self.draw_text(
                        pm,
                        &slot.value,
                        bx + 9.0 * s + pw + 5.0 * s,
                        pill_ty,
                        fs,
                        slot.accent,
                        true,
                    );
                }

                let p2_w = self.measure_prefix_px(&s2.prefix, label_fs, ar, s);
                let p3_w = self.measure_prefix_px(&s3.prefix, label_fs, ar, s);
                let max_pw = p2_w.max(p3_w).max(28.0 * s);
                let bar_x = 12.0 * s + max_pw + 8.0 * s;
                let val_right = 244.0 * s;

                for (idx, (slot, row_cy, fallback_col)) in
                    [(&s2, 56.0 * s, pal.up), (&s3, 79.0 * s, pal.down)]
                        .into_iter()
                        .enumerate()
                {
                    self.draw_prefix(pm, &slot.prefix, 12.0 * s, row_cy, label_fs, ar, aw, &pal);
                    if let Some(ratio) = slot.ratio {
                        let reserve_w = if Self::is_wide_value_metric(slot_key(config, idx + 2)) {
                            72.0 * s
                        } else {
                            42.0 * s
                        };
                        let row_bar_w = (val_right - bar_x - reserve_w).max(40.0 * s);
                        let bar_col = if slot.accent == pal.text_primary {
                            fallback_col
                        } else {
                            slot.accent
                        };
                        draw_progress_bar(
                            pm,
                            bar_x,
                            row_cy - 2.75 * s,
                            row_bar_w,
                            5.5 * s,
                            ratio,
                            pal.track,
                            rgba_to_color(bar_col),
                        );
                    }
                    self.draw_text_right(
                        pm,
                        &slot.value,
                        val_right,
                        row_cy - (12.4 * s) * 0.46,
                        12.4 * s,
                        pal.text_primary,
                        true,
                    );
                }

                draw_rounded_rect(
                    pm,
                    10.0 * s,
                    98.0 * s,
                    236.0 * s,
                    38.0 * s,
                    8.0 * s,
                    pal.sub_card,
                    Some((pal.divider, 1.0 * s)),
                );
                draw_sparkline(
                    pm,
                    14.0 * s,
                    102.0 * s,
                    228.0 * s,
                    30.0 * s,
                    &snap.history,
                    Color::from_rgba8(pal.up.0, pal.up.1, pal.up.2, 225),
                    Color::from_rgba8(pal.up.0, pal.up.1, pal.up.2, 40),
                    1.5 * s,
                );
                if let Some(temp) = snap.cpu_temp_c {
                    let temp_col = severity_color(
                        metric_severity(temp, TEMP_WARN_THRESHOLD, config.temp_alert_threshold),
                        pal.up,
                        &pal,
                    );
                    self.draw_text_right(
                        pm,
                        &format!("{:.0}°C", temp),
                        238.0 * s,
                        102.0 * s,
                        11.2 * s,
                        temp_col,
                        true,
                    );
                }
            }
            _ => {
                let fs = 13.2 * s;
                let label_fs = 11.6 * s;
                let pct_fs = 12.6 * s;
                let ar = label_fs * 0.30;
                let aw = 1.35 * s;

                let left_x = 12.0 * s;
                let p0_w = self.measure_prefix_px(&s0.prefix, label_fs, ar, s);
                let p1_w = self.measure_prefix_px(&s1.prefix, label_fs, ar, s);
                let left_vx = left_x + p0_w.max(p1_w) + 5.5 * s;
                let left_vw = if Self::is_wide_value_metric(slot_key(config, 0))
                    || Self::is_wide_value_metric(slot_key(config, 1))
                {
                    72.0 * s
                } else {
                    38.0 * s
                };

                let r1_cy = 24.5 * s;
                let r2_cy = 53.5 * s;

                self.draw_prefix(pm, &s0.prefix, left_x, r1_cy, label_fs, ar, aw, &pal);
                self.draw_text(pm, &s0.value, left_vx, r1_cy - fs * 0.46, fs, s0.accent, true);

                self.draw_prefix(pm, &s1.prefix, left_x, r2_cy, label_fs, ar, aw, &pal);
                self.draw_text(pm, &s1.value, left_vx, r2_cy - fs * 0.46, fs, s1.accent, true);

                let div_x = (left_vx + left_vw + 8.0 * s).min((logical_w - 102.0) * s);
                draw_vline(pm, div_x, 14.0 * s, 64.0 * s, pal.divider, 1.0 * s);

                let right_x = div_x + 10.0 * s;
                let right_end = (logical_w - 12.0) * s;
                let bar_w = (right_end - right_x).max(60.0 * s);

                let bar1_cy = if s2.ratio.is_some() { 20.5 * s } else { r1_cy };
                self.draw_prefix(pm, &s2.prefix, right_x, bar1_cy, label_fs, ar, aw, &pal);
                self.draw_text_right(
                    pm,
                    &s2.value,
                    right_end,
                    bar1_cy - pct_fs * 0.46,
                    pct_fs,
                    s2.accent,
                    true,
                );
                if let Some(r2) = s2.ratio {
                    draw_progress_bar(
                        pm,
                        right_x,
                        30.0 * s,
                        bar_w,
                        3.6 * s,
                        r2,
                        pal.track,
                        rgba_to_color(if s2.accent == pal.text_primary {
                            pal.up
                        } else {
                            s2.accent
                        }),
                    );
                }

                let bar2_cy = if s3.ratio.is_some() { 50.0 * s } else { r2_cy };
                self.draw_prefix(pm, &s3.prefix, right_x, bar2_cy, label_fs, ar, aw, &pal);
                self.draw_text_right(
                    pm,
                    &s3.value,
                    right_end,
                    bar2_cy - pct_fs * 0.46,
                    pct_fs,
                    s3.accent,
                    true,
                );
                if let Some(r3) = s3.ratio {
                    draw_progress_bar(
                        pm,
                        right_x,
                        59.5 * s,
                        bar_w,
                        3.6 * s,
                        r3,
                        pal.track,
                        rgba_to_color(if s3.accent == pal.text_primary {
                            pal.down
                        } else {
                            s3.accent
                        }),
                    );
                }
            }
        }

        self.float_pm = pixmap;
        self.float_pm.as_ref().unwrap()
    }

    /// 渲染靠边停靠模式下的圆形悬浮球（上弧 CPU、下弧内存、中心精简上传/下载网速）
    #[cfg(any(target_os = "windows", test))]
    pub fn render_floating_ball_into(
        &mut self,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> &Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let logical_d = FLOATING_BALL_LOGICAL_SIZE;
        let dim = (logical_d * s).round().max(48.0) as u32;
        let mut pixmap = self.ball_pm.take();
        let pm = ensure_pixmap(&mut pixmap, dim, dim);

        let alpha = (config.opacity.clamp(0.35, 1.0) * 255.0).round() as u8;
        let pal = ThemePalette::from_theme(theme, alpha);

        let cx = dim as f32 * 0.5;
        let cy = dim as f32 * 0.5;
        let r_outer = (logical_d * 0.5 - 1.5) * s;

        if let Some(circle) = PathBuilder::from_circle(cx, cy, r_outer) {
            let mut fill_paint = Paint::default();
            fill_paint.set_color(pal.bg);
            fill_paint.anti_alias = true;
            pm.fill_path(&circle, &fill_paint, FillRule::Winding, Transform::identity(), None);

            let mut stroke_paint = Paint::default();
            stroke_paint.set_color(pal.border);
            stroke_paint.anti_alias = true;
            let st = Stroke {
                width: 1.0 * s,
                ..Stroke::default()
            };
            pm.stroke_path(&circle, &stroke_paint, &st, Transform::identity(), None);
        }

        let r_arc = (logical_d * 0.5 - 5.4) * s;
        let arc_w = 3.2 * s;
        let cpu_ratio = (snap.cpu_usage / 100.0).clamp(0.0, 1.0);
        let cpu_color = severity_color(
            metric_severity(snap.cpu_usage, CPU_WARN_THRESHOLD, config.cpu_alert_threshold),
            pal.up,
            &pal,
        );
        draw_arc(pm, cx, cy, r_arc, -148.0, -32.0, pal.track, arc_w);
        if cpu_ratio > 0.005 {
            let sweep = (116.0 * cpu_ratio).max(3.5);
            draw_arc(
                pm,
                cx,
                cy,
                r_arc,
                -148.0,
                -148.0 + sweep,
                rgba_to_color(cpu_color),
                arc_w,
            );
        }

        let mem_ratio = (snap.mem_usage / 100.0).clamp(0.0, 1.0);
        let mem_color = severity_color(
            metric_severity(snap.mem_usage, MEM_WARN_THRESHOLD, config.mem_alert_threshold),
            pal.down,
            &pal,
        );
        draw_arc(pm, cx, cy, r_arc, 148.0, 32.0, pal.track, arc_w);
        if mem_ratio > 0.005 {
            let sweep = (116.0 * mem_ratio).max(3.5);
            draw_arc(
                pm,
                cx,
                cy,
                r_arc,
                148.0,
                148.0 - sweep,
                rgba_to_color(mem_color),
                arc_w,
            );
        }

        draw_hline(pm, cx - 14.0 * s, cy, cx + 14.0 * s, pal.divider, 0.8 * s);

        let up_text = Self::format_speed_compact(snap.net_tx_bps, &config.speed_unit);
        let down_text = Self::format_speed_compact(snap.net_rx_bps, &config.speed_unit);
        let speed_fs = 10.6 * s;
        let ar = 2.5 * s;
        let aw = (1.35 * s).max(1.2);
        let gap = 2.6 * s;

        let up_w = self.measure_text(&up_text, speed_fs, true);
        let up_gx = cx - (ar * 2.0 + gap + up_w) * 0.5;
        let up_cy = cy - 8.4 * s;
        draw_arrow_up(pm, up_gx + ar, up_cy, ar, rgba_to_color(pal.up), aw);
        self.draw_text(
            pm,
            &up_text,
            up_gx + ar * 2.0 + gap,
            up_cy - speed_fs * 0.48,
            speed_fs,
            pal.text_primary,
            true,
        );

        let down_w = self.measure_text(&down_text, speed_fs, true);
        let down_gx = cx - (ar * 2.0 + gap + down_w) * 0.5;
        let down_cy = cy + 8.6 * s;
        draw_arrow_down(pm, down_gx + ar, down_cy, ar, rgba_to_color(pal.down), aw);
        self.draw_text(
            pm,
            &down_text,
            down_gx + ar * 2.0 + gap,
            down_cy - speed_fs * 0.48,
            speed_fs,
            pal.text_primary,
            true,
        );

        self.ball_pm = pixmap;
        self.ball_pm.as_ref().unwrap()
    }

    /// 渲染 Fluent 2 任务栏超紧凑监控条
    #[cfg(any(target_os = "windows", test))]
    pub fn render_taskbar_strip_into(
        &mut self,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        logical_w: f32,
        logical_h: f32,
        scale: f32,
    ) -> &Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let pw = (logical_w * s).round().max(110.0) as u32;
        let ph = (logical_h * s).round().max(24.0) as u32;
        let mut pixmap = self.taskbar_pm.take();
        let pm = ensure_pixmap(&mut pixmap, pw, ph);

        let pal = ThemePalette::from_theme(theme, 210);
        let (draw_bg, bg_color, border_color, highlight_color) = match config.taskbar_bg_mode.as_str()
        {
            "transparent" => (false, Color::TRANSPARENT, Color::TRANSPARENT, Color::TRANSPARENT),
            "custom" => {
                let alpha = (config.taskbar_bg_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                if alpha == 0 {
                    (false, Color::TRANSPARENT, Color::TRANSPARENT, Color::TRANSPARENT)
                } else {
                    let (r, g, b) = parse_hex_rgb(&config.taskbar_bg_color).unwrap_or((20, 22, 26));
                    let bdr_a = (alpha / 6).min(36);
                    let bdr = if pal.is_light {
                        Color::from_rgba8(15, 23, 42, bdr_a)
                    } else {
                        Color::from_rgba8(255, 255, 255, bdr_a)
                    };
                    let hi = Color::from_rgba8(255, 255, 255, (alpha / 7).min(30));
                    (true, Color::from_rgba8(r, g, b, alpha), bdr, hi)
                }
            }
            _ => {
                let alpha = if config.taskbar_bg_opacity > 0.01 {
                    (config.taskbar_bg_opacity.clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    210
                };
                let bg = if pal.is_light {
                    Color::from_rgba8(244, 245, 247, alpha)
                } else {
                    Color::from_rgba8(32, 33, 37, alpha)
                };
                (true, bg, pal.border, pal.highlight)
            }
        };

        let rad = 7.0 * s;
        if draw_bg {
            draw_rounded_rect(
                pm,
                0.5 * s,
                0.5 * s,
                (logical_w - 1.0) * s,
                (logical_h - 1.0) * s,
                rad,
                bg_color,
                Some((border_color, 1.0 * s)),
            );
            draw_hline(pm, rad, 1.5 * s, (logical_w * s) - rad, highlight_color, 1.0 * s);
        } else {
            // 透明模式下填充 alpha=1 确保 Win32 UpdateLayeredWindow 整块区域可响应悬停与右键点击
            draw_rounded_rect(
                pm,
                0.0,
                0.0,
                logical_w * s,
                logical_h * s,
                rad,
                Color::from_rgba8(0, 0, 0, 1),
                None,
            );
        }

        let s0 = Self::resolve_slot(slot_key(config, 0), snap, config, &pal, true);
        let s1 = Self::resolve_slot(slot_key(config, 1), snap, config, &pal, true);
        let s2 = Self::resolve_slot(slot_key(config, 2), snap, config, &pal, true);
        let s3 = Self::resolve_slot(slot_key(config, 3), snap, config, &pal, true);

        match config.taskbar_layout.as_str() {
            "net_only" => {
                let fs = (logical_h * 0.315).clamp(11.8, 14.0) * s;
                let label_fs = (logical_h * 0.28).clamp(10.6, 12.4) * s;
                let mid_y = (logical_h * s) * 0.5;
                let row_step = fs * 1.18;
                let row1_cy = mid_y - row_step * 0.5;
                let row2_cy = mid_y + row_step * 0.5;
                let arrow_r = label_fs * 0.30;
                let arrow_w = 1.35 * s;

                let left_x = 8.5 * s;
                let p0_w = self.measure_prefix_px(&s0.prefix, label_fs, arrow_r, s);
                let p1_w = self.measure_prefix_px(&s1.prefix, label_fs, arrow_r, s);
                let val_x = left_x + p0_w.max(p1_w) + 5.0 * s;

                self.draw_prefix(pm, &s0.prefix, left_x, row1_cy, label_fs, arrow_r, arrow_w, &pal);
                self.draw_text(pm, &s0.value, val_x, row1_cy - fs * 0.46, fs, s0.accent, true);

                self.draw_prefix(pm, &s1.prefix, left_x, row2_cy, label_fs, arrow_r, arrow_w, &pal);
                self.draw_text(pm, &s1.value, val_x, row2_cy - fs * 0.46, fs, s1.accent, true);
            }
            "horizontal" => {
                self.draw_horizontal_slots(
                    pm,
                    [&s0, &s1, &s2, &s3],
                    config,
                    &pal,
                    10.0 * s,
                    (logical_h * s) * 0.5,
                    (logical_h * 0.305).clamp(11.6, 13.4) * s,
                    (logical_h * 0.27).clamp(10.4, 11.8) * s,
                    8.5 * s,
                    s,
                );
            }
            _ => {
                let fs = (logical_h * 0.315).clamp(11.8, 14.0) * s;
                let label_fs = (logical_h * 0.28).clamp(10.6, 12.4) * s;
                let mid_y = (logical_h * s) * 0.5;
                let row_step = fs * 1.18;
                let row1_cy = mid_y - row_step * 0.5;
                let row2_cy = mid_y + row_step * 0.5;
                let arrow_r = label_fs * 0.30;
                let arrow_w = 1.35 * s;

                let left_x = 8.5 * s;
                let p0_w = self.measure_prefix_px(&s0.prefix, label_fs, arrow_r, s);
                let p1_w = self.measure_prefix_px(&s1.prefix, label_fs, arrow_r, s);
                let left_val_x = left_x + p0_w.max(p1_w) + 5.0 * s;

                self.draw_prefix(pm, &s0.prefix, left_x, row1_cy, label_fs, arrow_r, arrow_w, &pal);
                self.draw_text(pm, &s0.value, left_val_x, row1_cy - fs * 0.46, fs, s0.accent, true);

                self.draw_prefix(pm, &s1.prefix, left_x, row2_cy, label_fs, arrow_r, arrow_w, &pal);
                self.draw_text(pm, &s1.value, left_val_x, row2_cy - fs * 0.46, fs, s1.accent, true);

                let p2_w = self.measure_prefix_px(&s2.prefix, label_fs, arrow_r, s);
                let p3_w = self.measure_prefix_px(&s3.prefix, label_fs, arrow_r, s);
                let right_vw = if Self::is_wide_value_metric(slot_key(config, 2))
                    || Self::is_wide_value_metric(slot_key(config, 3))
                {
                    72.0 * s
                } else {
                    34.0 * s
                };
                let left_vw = if Self::is_wide_value_metric(slot_key(config, 0))
                    || Self::is_wide_value_metric(slot_key(config, 1))
                {
                    70.0 * s
                } else {
                    34.0 * s
                };
                let right_col_need = p2_w.max(p3_w) + 8.0 * s + right_vw;
                let div_x_px = ((logical_w - 8.5) * s - right_col_need - 9.0 * s)
                    .max(left_val_x + left_vw);

                let div_half = (row_step * 0.5) + (fs * 0.36);
                draw_vline(
                    pm,
                    div_x_px,
                    (mid_y - div_half).max(4.0 * s),
                    (mid_y + div_half).min((logical_h - 4.0) * s),
                    pal.divider,
                    1.0 * s,
                );

                let stat_x = div_x_px + 9.0 * s;
                let stat_right = (logical_w - 8.5) * s;

                self.draw_prefix(pm, &s2.prefix, stat_x, row1_cy, label_fs, arrow_r, arrow_w, &pal);
                self.draw_text_right(
                    pm,
                    &s2.value,
                    stat_right,
                    row1_cy - fs * 0.46,
                    fs,
                    s2.accent,
                    true,
                );

                self.draw_prefix(pm, &s3.prefix, stat_x, row2_cy, label_fs, arrow_r, arrow_w, &pal);
                self.draw_text_right(
                    pm,
                    &s3.value,
                    stat_right,
                    row2_cy - fs * 0.46,
                    fs,
                    s3.accent,
                    true,
                );
            }
        }

        self.taskbar_pm = pixmap;
        self.taskbar_pm.as_ref().unwrap()
    }

    /// 计算渲染帧内容签名：使用零堆分配的量化整数桶，未变化时可跳过重绘与 GDI 提交
    #[cfg(any(target_os = "windows", test))]
    pub fn floating_render_sig(
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
        is_docked: bool,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        is_docked.hash(&mut h);
        theme.mode.hash(&mut h);
        theme.accent.hash(&mut h);
        ((scale * 100.0).round() as u32).hash(&mut h);
        ((config.opacity * 100.0).round() as u32).hash(&mut h);
        config.speed_unit.hash(&mut h);
        if is_docked {
            (snap.cpu_usage.round() as i32).hash(&mut h);
            (snap.mem_usage.round() as i32).hash(&mut h);
            metric_severity(snap.cpu_usage, CPU_WARN_THRESHOLD, config.cpu_alert_threshold).hash(&mut h);
            metric_severity(snap.mem_usage, MEM_WARN_THRESHOLD, config.mem_alert_threshold).hash(&mut h);
            quantized_speed_compact_key(snap.net_tx_bps, &config.speed_unit).hash(&mut h);
            quantized_speed_compact_key(snap.net_rx_bps, &config.speed_unit).hash(&mut h);
            return h.finish();
        }
        config.floating_layout.hash(&mut h);
        hash_slots_sig(&mut h, snap, config);
        if config.floating_layout == "detailed" {
            snap.history.len().hash(&mut h);
            for pt in &snap.history {
                (pt.cpu.round() as i32).hash(&mut h);
            }
            snap.cpu_temp_c
                .map(|t| {
                    (
                        t.round() as i32,
                        metric_severity(t, TEMP_WARN_THRESHOLD, config.temp_alert_threshold),
                    )
                })
                .hash(&mut h);
        }
        h.finish()
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn taskbar_render_sig(
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        logical_w: f32,
        logical_h: f32,
        scale: f32,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        theme.mode.hash(&mut h);
        theme.accent.hash(&mut h);
        ((scale * 100.0).round() as u32).hash(&mut h);
        ((logical_w * 10.0).round() as u32).hash(&mut h);
        ((logical_h * 10.0).round() as u32).hash(&mut h);
        config.taskbar_layout.hash(&mut h);
        config.taskbar_bg_mode.hash(&mut h);
        config.taskbar_bg_color.hash(&mut h);
        ((config.taskbar_bg_opacity * 100.0).round() as u32).hash(&mut h);
        config.speed_unit.hash(&mut h);
        hash_slots_sig(&mut h, snap, config);
        h.finish()
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn tray_tip_sig(snap: &MetricsSnapshot, config: &MonitorConfig) -> u64 {
        let mut h = DefaultHasher::new();
        config.speed_unit.hash(&mut h);
        quantized_speed_key(snap.net_tx_bps, &config.speed_unit).hash(&mut h);
        quantized_speed_key(snap.net_rx_bps, &config.speed_unit).hash(&mut h);
        (snap.cpu_usage.round() as i32).hash(&mut h);
        (snap.mem_usage.round() as i32).hash(&mut h);
        h.finish()
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn hover_render_sig(
        snap: &MetricsSnapshot,
        traffic_summary: (u64, u64, u64, u64),
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        theme.mode.hash(&mut h);
        theme.accent.hash(&mut h);
        ((scale * 100.0).round() as u32).hash(&mut h);
        config.net_interface.hash(&mut h);
        config.speed_unit.hash(&mut h);
        snap.active_interface.hash(&mut h);
        quantized_speed_key(snap.net_tx_bps, &config.speed_unit).hash(&mut h);
        quantized_speed_key(snap.net_rx_bps, &config.speed_unit).hash(&mut h);
        quantized_bytes_key(traffic_summary.0).hash(&mut h);
        quantized_bytes_key(traffic_summary.1).hash(&mut h);
        quantized_bytes_key(traffic_summary.2.saturating_add(traffic_summary.3)).hash(&mut h);
        (snap.cpu_usage.round() as i32).hash(&mut h);
        (snap.mem_usage.round() as i32).hash(&mut h);
        metric_severity(snap.cpu_usage, CPU_WARN_THRESHOLD, config.cpu_alert_threshold).hash(&mut h);
        metric_severity(snap.mem_usage, MEM_WARN_THRESHOLD, config.mem_alert_threshold).hash(&mut h);
        (((snap.mem_used_bytes as f64 / 1_073_741_824.0) * 10.0).round() as u32).hash(&mut h);
        ((snap.mem_total_bytes as f64 / 1_073_741_824.0).round().max(0.0) as u32).hash(&mut h);
        snap.cpu_temp_c.map(|t| t.round() as i32).hash(&mut h);
        for p in snap.top_processes.iter().take(3) {
            p.pid.hash(&mut h);
            p.name.hash(&mut h);
            ((p.cpu_percent * 10.0).round() as i32).hash(&mut h);
            (p.memory_bytes / 1_048_576).hash(&mut h);
        }
        h.finish()
    }

    /// 渲染原生 Fluent 2 鼠标悬停详情弹卡（0 WebView 内存，展示网卡/累计流量/负载/Top3进程）
    #[cfg(any(target_os = "windows", test))]
    pub fn render_hover_card_into(
        &mut self,
        snap: &MetricsSnapshot,
        traffic_summary: (u64, u64, u64, u64),
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> &Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let logical_w = 276.0f32;
        let logical_h = 224.0f32;
        let pw = (logical_w * s).round() as u32;
        let ph = (logical_h * s).round() as u32;
        let mut pixmap = self.hover_pm.take();
        let pm = ensure_pixmap(&mut pixmap, pw, ph);

        let pal = ThemePalette::from_theme(theme, 248);

        let radius = 10.0 * s;
        draw_rounded_rect(
            pm,
            0.5 * s,
            0.5 * s,
            (logical_w - 1.0) * s,
            (logical_h - 1.0) * s,
            radius,
            pal.bg,
            Some((pal.border, 1.0 * s)),
        );
        draw_hline(pm, radius, 1.5 * s, (logical_w * s) - radius, pal.highlight, 1.0 * s);

        let mode_badge = match config.net_interface.as_str() {
            "auto" => "自动",
            "all" | "" => "汇总",
            _ => "手动",
        };
        let iface_title = if snap.active_interface == "all" {
            "全部物理网卡".to_string()
        } else {
            truncate_chars(&snap.active_interface, 18)
        };
        let title_fs = 12.2 * s;
        let sub_fs = 10.6 * s;
        self.draw_text(pm, &iface_title, 14.0 * s, 12.0 * s, title_fs, pal.text_primary, false);

        let badge_w = 36.0 * s;
        let badge_h = 18.0 * s;
        let badge_x = (logical_w - 14.0) * s - badge_w;
        draw_rounded_rect(pm, badge_x, 10.5 * s, badge_w, badge_h, 5.0 * s, pal.pill_bg, None);
        let bw = self.measure_text(mode_badge, sub_fs, false);
        self.draw_text(
            pm,
            mode_badge,
            badge_x + (badge_w - bw) * 0.5,
            13.8 * s,
            sub_fs,
            pal.up,
            false,
        );

        draw_rounded_rect(
            pm,
            12.0 * s,
            34.0 * s,
            (logical_w - 24.0) * s,
            52.0 * s,
            8.0 * s,
            pal.sub_card,
            Some((pal.divider, 1.0 * s)),
        );
        let up_str = Self::format_speed(snap.net_tx_bps, &config.speed_unit);
        let down_str = Self::format_speed(snap.net_rx_bps, &config.speed_unit);
        let spd_fs = 12.2 * s;
        let ar = sub_fs * 0.30;
        let aw = 1.25 * s;

        let spd_cy = 48.0 * s;
        draw_arrow_up(pm, 22.0 * s, spd_cy, ar, rgba_to_color(pal.up), aw);
        self.draw_text(pm, &up_str, 29.5 * s, spd_cy - spd_fs * 0.46, spd_fs, pal.text_primary, true);

        draw_arrow_down(pm, 146.0 * s, spd_cy, ar, rgba_to_color(pal.down), aw);
        self.draw_text(pm, &down_str, 153.5 * s, spd_cy - spd_fs * 0.46, spd_fs, pal.text_primary, true);

        let today_str = format!(
            "今日 {} / {}",
            Self::format_bytes(traffic_summary.0),
            Self::format_bytes(traffic_summary.1)
        );
        let month_str = format!(
            "本月 {}",
            Self::format_bytes(traffic_summary.2.saturating_add(traffic_summary.3))
        );
        let meta_y = 66.5 * s;
        self.draw_text(pm, &today_str, 20.0 * s, meta_y, 10.2 * s, pal.text_muted, false);
        self.draw_text_right(pm, &month_str, (logical_w - 20.0) * s, meta_y, 10.2 * s, pal.text_muted, false);

        let cpu_pct = snap.cpu_usage.round() as u32;
        let mem_pct = snap.mem_usage.round() as u32;
        let cpu_col = severity_color(
            metric_severity(snap.cpu_usage, CPU_WARN_THRESHOLD, config.cpu_alert_threshold),
            pal.up,
            &pal,
        );
        let mem_col = severity_color(
            metric_severity(snap.mem_usage, MEM_WARN_THRESHOLD, config.mem_alert_threshold),
            pal.down,
            &pal,
        );

        let cpu_label = if let Some(t) = snap.cpu_temp_c {
            format!("CPU  {:.0}°C", t)
        } else {
            "CPU".to_string()
        };
        self.draw_text(pm, &cpu_label, 14.0 * s, 96.0 * s, 10.8 * s, pal.text_muted, false);
        self.draw_text_right(pm, &format!("{cpu_pct}%"), (logical_w - 14.0) * s, 95.5 * s, 11.4 * s, pal.text_primary, true);
        draw_progress_bar(
            pm,
            14.0 * s,
            111.5 * s,
            (logical_w - 28.0) * s,
            4.2 * s,
            (snap.cpu_usage / 100.0).clamp(0.0, 1.0),
            pal.track,
            rgba_to_color(cpu_col),
        );

        let mem_used_gb = (snap.mem_used_bytes as f64) / 1_073_741_824.0;
        let mem_total_gb = (snap.mem_total_bytes as f64) / 1_073_741_824.0;
        let mem_label = format!("MEM  {mem_used_gb:.1} / {mem_total_gb:.0} GB");
        self.draw_text(pm, &mem_label, 14.0 * s, 122.0 * s, 10.8 * s, pal.text_muted, false);
        self.draw_text_right(pm, &format!("{mem_pct}%"), (logical_w - 14.0) * s, 121.5 * s, 11.4 * s, pal.text_primary, true);
        draw_progress_bar(
            pm,
            14.0 * s,
            137.5 * s,
            (logical_w - 28.0) * s,
            4.2 * s,
            (snap.mem_usage / 100.0).clamp(0.0, 1.0),
            pal.track,
            rgba_to_color(mem_col),
        );

        draw_hline(pm, 14.0 * s, 150.0 * s, (logical_w - 14.0) * s, pal.divider, 1.0 * s);
        self.draw_text(pm, "高负载进程 Top 3", 14.0 * s, 156.0 * s, 10.2 * s, pal.text_muted, false);
        self.draw_text_right(pm, "任务栏右键切网卡", (logical_w - 14.0) * s, 156.0 * s, 9.8 * s, pal.text_muted, false);

        for (idx, proc_item) in snap.top_processes.iter().take(3).enumerate() {
            let py = (173.0 + (idx as f32) * 15.5) * s;
            let pname = truncate_chars(&proc_item.name, 19);
            self.draw_text(pm, &pname, 14.0 * s, py, 10.6 * s, pal.text_primary, false);
            let mem_mb = (proc_item.memory_bytes as f64) / 1_048_576.0;
            let stat = format!("{:.1}%  {:.0}M", proc_item.cpu_percent, mem_mb);
            self.draw_text_right(pm, &stat, (logical_w - 14.0) * s, py, 10.4 * s, pal.text_muted, true);
        }

        self.hover_pm = pixmap;
        self.hover_pm.as_ref().unwrap()
    }

    fn pick_font_slot_for_char(&mut self, ch: char, mono: bool) -> Option<FontSlot> {
        let cache_key = (mono, ch);
        if let Some(&cached) = self.char_slot_cache.get(&cache_key) {
            return cached;
        }
        let resolved = self.resolve_font_slot_uncached(ch, mono);
        if self.char_slot_cache.len() >= 512 {
            self.char_slot_cache.retain(|(_, c), _| c.is_ascii());
            if self.char_slot_cache.len() >= 512 {
                self.char_slot_cache.clear();
            }
        }
        self.char_slot_cache.insert(cache_key, resolved);
        resolved
    }

    fn resolve_font_slot_uncached(&mut self, ch: char, mono: bool) -> Option<FontSlot> {
        let (primary_slot, primary_ref, fallback_slot, fallback_ref) = if mono {
            (
                FontSlot::Mono,
                self.mono_font.as_ref(),
                FontSlot::Sans,
                self.font.as_ref(),
            )
        } else {
            (
                FontSlot::Sans,
                self.font.as_ref(),
                FontSlot::Mono,
                self.mono_font.as_ref(),
            )
        };
        if let Some(f) = primary_ref {
            if f.lookup_glyph_index(ch) != 0 {
                return Some(primary_slot);
            }
        }
        if let Some(f) = fallback_ref {
            if f.lookup_glyph_index(ch) != 0 {
                return Some(fallback_slot);
            }
        }
        // 非 ASCII 字符且主/等宽字体缺失时才按需加载 CJK 字体
        if !ch.is_ascii() {
            self.ensure_cjk_loaded();
            if let Some(cjk) = self.cjk_font.as_ref() {
                if cjk.lookup_glyph_index(ch) != 0 {
                    return Some(FontSlot::Cjk);
                }
            }
        }
        if self.mono_font.is_some() && mono {
            Some(FontSlot::Mono)
        } else if self.font.is_some() {
            Some(FontSlot::Sans)
        } else if self.mono_font.is_some() {
            Some(FontSlot::Mono)
        } else if self.cjk_font.is_some() {
            Some(FontSlot::Cjk)
        } else {
            None
        }
    }

    fn get_cached_glyph(&mut self, ch: char, px_size: f32, mono: bool) -> Option<&CachedGlyph> {
        let key = self.ensure_glyph_cached(ch, px_size, mono)?;
        self.glyph_cache.get(&key)
    }

    fn ensure_glyph_cached(
        &mut self,
        ch: char,
        px_size: f32,
        mono: bool,
    ) -> Option<(FontSlot, char, u16)> {
        let slot = self.pick_font_slot_for_char(ch, mono)?;
        let size_tenths = (px_size * 10.0).round().clamp(10.0, 1200.0) as u16;
        let key = (slot, ch, size_tenths);
        self.glyph_seq = self.glyph_seq.wrapping_add(1);
        let seq = self.glyph_seq;
        if let Some(existing) = self.glyph_cache.get_mut(&key) {
            existing.last_used = seq;
            return Some(key);
        }
        if self.glyph_cache.len() >= MAX_GLYPH_CACHE_ENTRIES {
            // 优先保留高频 ASCII 与近期使用过的非 ASCII 字形，避免反复光栅化
            let cutoff = seq.saturating_sub(256);
            self.glyph_cache
                .retain(|(_, c, _), g| c.is_ascii() || g.last_used >= cutoff);
            if self.glyph_cache.len() >= MAX_GLYPH_CACHE_ENTRIES {
                self.glyph_cache.retain(|(_, c, _), _| c.is_ascii());
            }
            if self.glyph_cache.len() >= MAX_GLYPH_CACHE_ENTRIES {
                self.glyph_cache.clear();
            }
        }
        let font_ref = match slot {
            FontSlot::Sans => self.font.as_ref()?,
            FontSlot::Mono => self.mono_font.as_ref()?,
            FontSlot::Cjk => self.cjk_font.as_ref()?,
        };
        let (metrics, bitmap) = font_ref.rasterize(ch, size_tenths as f32 / 10.0);
        self.glyph_cache.insert(
            key,
            CachedGlyph {
                width: metrics.width,
                height: metrics.height,
                xmin: metrics.xmin,
                ymin: metrics.ymin,
                advance_width: metrics.advance_width,
                last_used: seq,
                bitmap,
            },
        );
        Some(key)
    }

    fn measure_text(&mut self, text: &str, px_size: f32, mono: bool) -> f32 {
        let mut total = 0.0f32;
        for ch in text.chars() {
            if let Some(glyph) = self.get_cached_glyph(ch, px_size, mono) {
                total += glyph.advance_width;
            } else {
                total += px_size * 0.62;
            }
        }
        total
    }

    fn draw_text_right(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        right_x: f32,
        y: f32,
        px_size: f32,
        rgba: Rgba8,
        mono: bool,
    ) {
        if !self.has_any_font() && !text.is_ascii() && !self.cjk_loaded {
            self.ensure_cjk_loaded();
        }
        if !self.has_any_font() {
            let scale = (px_size / 8.0).max(1.0);
            let w = (text.chars().count() as f32) * 6.0 * scale;
            self.draw_text(pixmap, text, right_x - w, y, px_size, rgba, mono);
            return;
        }
        // 单遍完成字形解析、缓存与测宽，避免 draw_text_right 重复查表
        let mut keys: [Option<(FontSlot, char, u16)>; 64] = [None; 64];
        let mut overflow: Vec<Option<(FontSlot, char, u16)>> = Vec::new();
        let mut count = 0usize;
        let mut total_w = 0.0f32;
        for ch in text.chars() {
            let k = self.ensure_glyph_cached(ch, px_size, mono);
            let adv = k
                .and_then(|key| self.glyph_cache.get(&key))
                .map(|g| g.advance_width)
                .unwrap_or(px_size * 0.62);
            total_w += adv;
            if count < 64 {
                keys[count] = k;
            } else {
                if overflow.is_empty() {
                    overflow.reserve(16);
                }
                overflow.push(k);
            }
            count += 1;
        }

        let mut cursor_x = right_x - total_w;
        let baseline = y + px_size * 0.82;
        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let pixels = pixmap.data_mut();
        for i in 0..count {
            let k = if i < 64 { keys[i] } else { overflow[i - 64] };
            let Some(glyph) = k.and_then(|key| self.glyph_cache.get(&key)) else {
                cursor_x += px_size * 0.62;
                continue;
            };
            blit_glyph(pixels, pw, ph, cursor_x, baseline, glyph, rgba);
            cursor_x += glyph.advance_width;
        }
    }

    fn draw_text(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        y: f32,
        px_size: f32,
        rgba: Rgba8,
        mono: bool,
    ) {
        if !self.has_any_font() && !text.is_ascii() && !self.cjk_loaded {
            self.ensure_cjk_loaded();
        }
        if self.has_any_font() {
            let mut cursor_x = x;
            let baseline = y + px_size * 0.82;
            let pw = pixmap.width() as i32;
            let ph = pixmap.height() as i32;
            let pixels = pixmap.data_mut();

            for ch in text.chars() {
                let Some(glyph) = self.get_cached_glyph(ch, px_size, mono) else {
                    cursor_x += px_size * 0.62;
                    continue;
                };
                blit_glyph(pixels, pw, ph, cursor_x, baseline, glyph, rgba);
                cursor_x += glyph.advance_width;
            }
            return;
        }

        let scale = (px_size / 8.0).max(1.0);
        let mut cx = x;
        for ch in text.chars() {
            draw_bitmap_char(pixmap, ch, cx, y, scale, rgba);
            cx += 6.0 * scale;
        }
    }
}

#[inline]
fn blit_glyph(
    pixels: &mut [u8],
    pw: i32,
    ph: i32,
    cursor_x: f32,
    baseline: f32,
    glyph: &CachedGlyph,
    rgba: Rgba8,
) {
    let gx0 = (cursor_x + glyph.xmin as f32).round() as i32;
    let gy0 = (baseline - glyph.height as f32 - glyph.ymin as f32).round() as i32;
    let gw = glyph.width as i32;
    let gh = glyph.height as i32;
    let row_start = (-gy0).max(0).min(gh) as usize;
    let row_end = (ph - gy0).max(0).min(gh) as usize;
    let col_start = (-gx0).max(0).min(gw) as usize;
    let col_end = (pw - gx0).max(0).min(gw) as usize;
    if row_start >= row_end || col_start >= col_end {
        return;
    }
    let pw_usize = pw as usize;
    for row in row_start..row_end {
        let py_off = (gy0 + row as i32) as usize * pw_usize;
        let row_off = row * glyph.width;
        for col in col_start..col_end {
            let cov = glyph.bitmap[row_off + col];
            if cov == 0 {
                continue;
            }
            let idx = (py_off + (gx0 + col as i32) as usize) * 4;
            blend_premul_pixel(&mut pixels[idx..idx + 4], rgba, cov);
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn quantized_speed_key(bps: u64, unit: &str) -> (u8, u32) {
    let (val, tier, _, _) = speed_unit_parts(bps, unit);
    let scaled = if tier == 0 || val >= 100.0 {
        val.round() as u32
    } else if val >= 10.0 {
        (val * 10.0).round() as u32
    } else {
        (val * 100.0).round() as u32
    };
    (tier, scaled)
}

#[cfg(any(target_os = "windows", test))]
fn quantized_speed_compact_key(bps: u64, unit: &str) -> (u8, u32) {
    let (val, tier, _, _) = speed_unit_parts(bps, unit);
    let scaled = if tier == 0 || val >= 10.0 {
        val.round() as u32
    } else {
        (val * 10.0).round() as u32
    };
    (tier, scaled)
}

#[cfg(any(target_os = "windows", test))]
fn quantized_bytes_key(bytes: u64) -> (u8, u32) {
    let b = bytes as f64;
    if b >= 1_099_511_627_776.0 {
        (4, ((b / 1_099_511_627_776.0) * 100.0).round() as u32)
    } else if b >= 1_073_741_824.0 {
        (3, ((b / 1_073_741_824.0) * 100.0).round() as u32)
    } else if b >= 1_048_576.0 {
        (2, ((b / 1_048_576.0) * 10.0).round() as u32)
    } else if b >= 1_024.0 {
        (1, (b / 1_024.0).round() as u32)
    } else {
        (0, bytes as u32)
    }
}

#[cfg(any(target_os = "windows", test))]
fn hash_slots_sig(h: &mut DefaultHasher, snap: &MetricsSnapshot, config: &MonitorConfig) {
    for idx in 0..4 {
        let k = slot_key(config, idx);
        k.hash(h);
        config.metric_labels.get(k).hash(h);
        match k {
            "net_up" => quantized_speed_key(snap.net_tx_bps, &config.speed_unit).hash(h),
            "net_down" => quantized_speed_key(snap.net_rx_bps, &config.speed_unit).hash(h),
            "cpu" => {
                (snap.cpu_usage.round() as i32).hash(h);
                metric_severity(snap.cpu_usage, CPU_WARN_THRESHOLD, config.cpu_alert_threshold)
                    .hash(h);
            }
            "mem" => {
                (snap.mem_usage.round() as i32).hash(&mut *h);
                metric_severity(snap.mem_usage, MEM_WARN_THRESHOLD, config.mem_alert_threshold)
                    .hash(h);
            }
            "gpu" => {
                snap.gpu_usage
                    .map(|g| (g.round() as i32, metric_severity(g, GPU_WARN_THRESHOLD, GPU_DANGER_THRESHOLD)))
                    .hash(h);
            }
            "disk_usage" => {
                let pct_f = if snap.disk_total_bytes > 0 {
                    ((snap.disk_used_bytes as f64 / snap.disk_total_bytes as f64) * 100.0) as f32
                } else {
                    0.0
                };
                (
                    pct_f.round() as i32,
                    metric_severity(pct_f, DISK_WARN_THRESHOLD, DISK_DANGER_THRESHOLD),
                )
                    .hash(h);
            }
            "disk_io" => {
                quantized_speed_key(
                    snap.disk_read_bps.saturating_add(snap.disk_write_bps),
                    "bytes",
                )
                .hash(h);
            }
            "cpu_temp" => {
                snap.cpu_temp_c
                    .map(|t| {
                        (
                            t.round() as i32,
                            metric_severity(t, TEMP_WARN_THRESHOLD, config.temp_alert_threshold),
                        )
                    })
                    .hash(h);
            }
            _ => {}
        }
    }
}

fn rgba_to_color(c: Rgba8) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, c.3)
}

#[inline]
fn div_255(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

#[inline]
fn blend_premul_pixel(dst: &mut [u8], rgba: Rgba8, coverage: u8) {
    let sa = if coverage == 255 {
        rgba.3 as u32
    } else {
        div_255(rgba.3 as u32 * coverage as u32)
    };
    if sa == 0 {
        return;
    }
    if sa == 255 {
        dst[0] = rgba.0;
        dst[1] = rgba.1;
        dst[2] = rgba.2;
        dst[3] = 255;
        return;
    }
    let sr = div_255(rgba.0 as u32 * sa);
    let sg = div_255(rgba.1 as u32 * sa);
    let sb = div_255(rgba.2 as u32 * sa);
    let inv = 255 - sa;

    dst[0] = (sr + div_255(dst[0] as u32 * inv)).min(255) as u8;
    dst[1] = (sg + div_255(dst[1] as u32 * inv)).min(255) as u8;
    dst[2] = (sb + div_255(dst[2] as u32 * inv)).min(255) as u8;
    dst[3] = (sa + div_255(dst[3] as u32 * inv)).min(255) as u8;
}

fn load_first_font(candidates: &[&str]) -> Option<Font> {
    for path in candidates {
        if let Ok(bytes) = fs::read(path) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return Some(font);
            }
        }
    }
    None
}

fn draw_arrow_up(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy + r);
    pb.line_to(cx, cy - r);
    pb.move_to(cx - r * 0.72, cy - r * 0.22);
    pb.line_to(cx, cy - r);
    pb.line_to(cx + r * 0.72, cy - r * 0.22);
    stroke_round_path(pixmap, pb, color, width);
}

fn draw_arrow_down(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - r);
    pb.line_to(cx, cy + r);
    pb.move_to(cx - r * 0.72, cy + r * 0.22);
    pb.line_to(cx, cy + r);
    pb.line_to(cx + r * 0.72, cy + r * 0.22);
    stroke_round_path(pixmap, pb, color, width);
}

fn stroke_round_path(pixmap: &mut Pixmap, pb: PathBuilder, color: Color, width: f32) {
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn draw_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    fill: Color,
    stroke: Option<(Color, f32)>,
) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(fill);
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);

    if let Some((sc, sw)) = stroke {
        let mut sp = Paint::default();
        sp.set_color(sc);
        sp.anti_alias = true;
        let st = Stroke {
            width: sw,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &sp, &st, Transform::identity(), None);
    }
}

fn draw_hline(pixmap: &mut Pixmap, x0: f32, y: f32, x1: f32, color: Color, width: f32) {
    if x1 <= x0 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y);
    pb.line_to(x1, y);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_vline(pixmap: &mut Pixmap, x: f32, y0: f32, y1: f32, color: Color, width: f32) {
    if y1 <= y0 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x, y0);
    pb.line_to(x, y1);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_progress_bar(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    ratio: f32,
    track: Color,
    fill: Color,
) {
    let rad = h * 0.5;
    draw_rounded_rect(pixmap, x, y, w, h, rad, track, None);
    let fw = (w * ratio.clamp(0.0, 1.0)).max(if ratio > 0.01 { h } else { 0.0 });
    if fw > 0.5 {
        draw_rounded_rect(pixmap, x, y, fw, h, rad, fill, None);
    }
}

#[cfg(any(target_os = "windows", test))]
fn draw_arc(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    color: Color,
    width: f32,
) {
    let span = end_deg - start_deg;
    if span.abs() < 0.1 || radius <= 0.5 {
        return;
    }
    let steps = ((span.abs() / 3.0).ceil() as usize).clamp(8, 72);
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let rad = (start_deg + span * t).to_radians();
        let x = cx + radius * rad.cos();
        let y = cy + radius * rad.sin();
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    stroke_round_path(pixmap, pb, color, width);
}

fn draw_sparkline(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    history: &[crate::metrics::HistoryPoint],
    stroke_color: Color,
    fill_color: Color,
    stroke_width: f32,
) {
    if history.len() < 2 {
        return;
    }
    let step = w / (history.len() - 1) as f32;
    let mut line_pb = PathBuilder::new();
    let mut area_pb = PathBuilder::new();

    for (i, pt) in history.iter().enumerate() {
        let px = x + i as f32 * step;
        let py = y + h - (pt.cpu.clamp(0.0, 100.0) / 100.0) * h;
        if i == 0 {
            line_pb.move_to(px, py);
            area_pb.move_to(px, y + h);
            area_pb.line_to(px, py);
        } else {
            line_pb.line_to(px, py);
            area_pb.line_to(px, py);
        }
    }
    area_pb.line_to(x + w, y + h);
    area_pb.close();

    if let Some(area) = area_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(fill_color);
        paint.anti_alias = true;
        pixmap.fill_path(&area, &paint, FillRule::Winding, Transform::identity(), None);
    }
    stroke_round_path(pixmap, line_pb, stroke_color, stroke_width);
}

fn draw_bitmap_char(
    pixmap: &mut Pixmap,
    ch: char,
    x: f32,
    y: f32,
    scale: f32,
    rgba: Rgba8,
) {
    let glyph: [u8; 7] = match ch.to_ascii_uppercase() {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        '%' => [0b11001, 0b11010, 0b00100, 0b00100, 0b01011, 0b10011, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        '/' => [0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0b00000],
        _ => return,
    };

    let mut paint = Paint::default();
    paint.set_color(rgba_to_color(rgba));
    for (r, bits) in glyph.iter().enumerate() {
        for c in 0..5 {
            if (bits & (1 << (4 - c))) != 0 {
                if let Some(rect) = Rect::from_xywh(
                    x + c as f32 * scale,
                    y + r as f32 * scale,
                    scale,
                    scale,
                ) {
                    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
                }
            }
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let s = hex.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some((r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::HistoryPoint;

    #[test]
    fn renders_floating_and_taskbar_pixmaps_with_lazy_cjk() {
        let mut renderer = FluentRenderer::new();
        assert!(!renderer.cjk_loaded);

        let snap = MetricsSnapshot {
            timestamp_ms: 0,
            cpu_usage: 37.5,
            cpu_cores: vec![37.5],
            cpu_brand: "Test CPU".into(),
            mem_used_bytes: 8_000_000_000,
            mem_total_bytes: 16_000_000_000,
            mem_usage: 50.0,
            net_rx_bps: 1_572_864,
            net_tx_bps: 262_144,
            active_interface: "all".into(),
            interfaces: vec![],
            disk_read_bps: 0,
            disk_write_bps: 0,
            disk_used_bytes: 0,
            disk_total_bytes: 0,
            cpu_temp_c: Some(54.0),
            gpu_usage: Some(42.0),
            top_processes: vec![],
            latest_point: HistoryPoint {
                ts_ms: 2,
                cpu: 37.5,
                mem: 50.0,
                rx_bps: 2000,
                tx_bps: 900,
            },
            history: vec![
                HistoryPoint {
                    ts_ms: 1,
                    cpu: 20.0,
                    mem: 48.0,
                    rx_bps: 1000,
                    tx_bps: 500,
                },
                HistoryPoint {
                    ts_ms: 2,
                    cpu: 37.5,
                    mem: 50.0,
                    rx_bps: 2000,
                    tx_bps: 900,
                },
            ],
            uptime_secs: 120,
        };
        let mut cfg = MonitorConfig::default();
        let theme = RuntimeTheme {
            mode: "dark".into(),
            material: "mica".into(),
            accent: "#68C6F8".into(),
        };

        // 纯 ASCII 槽位渲染不应触发 CJK 字体加载
        {
            let p1 = renderer.render_floating_into(&snap, &cfg, &theme, 1.5);
            assert!(p1.width() > 280 && p1.height() > 90);
        }
        assert!(!renderer.cjk_loaded);
        assert!(!renderer.glyph_cache.is_empty());

        cfg.floating_layout = "detailed".into();
        assert!(renderer.render_floating_into(&snap, &cfg, &theme, 1.5).width() > 300);

        cfg.floating_layout = "horizontal".into();
        assert!(renderer.render_floating_into(&snap, &cfg, &theme, 1.5).width() > 400);

        assert!(renderer
            .render_taskbar_strip_into(&snap, &cfg, &theme, 182.0, 44.0, 1.5)
            .width()
            > 260);

        let mut snap_hover = snap.clone();
        snap_hover.active_interface = "WLAN".into();
        snap_hover.top_processes = vec![
            crate::metrics::ProcessMetric {
                pid: 101,
                name: "chrome.exe".into(),
                cpu_percent: 14.2,
                memory_bytes: 820_000_000,
                disk_read_bps: 0,
                disk_write_bps: 0,
            },
            crate::metrics::ProcessMetric {
                pid: 202,
                name: "Code.exe".into(),
                cpu_percent: 8.6,
                memory_bytes: 640_000_000,
                disk_read_bps: 0,
                disk_write_bps: 0,
            },
        ];
        let traffic_summary = (1_340_000_000, 195_000_000, 45_800_000_000, 5_400_000_000);

        cfg.taskbar_bg_mode = "auto".into();
        cfg.taskbar_layout = "net_only".into();
        assert!(renderer
            .render_taskbar_strip_into(&snap_hover, &cfg, &theme, 104.0, 44.0, 1.5)
            .width()
            > 140);

        cfg.taskbar_layout = "horizontal".into();
        assert!(renderer
            .render_taskbar_strip_into(&snap_hover, &cfg, &theme, 324.0, 44.0, 1.5)
            .width()
            > 460);

        // 渲染含中文的悬停卡会按需加载 CJK 字体
        assert!(renderer
            .render_hover_card_into(&snap_hover, traffic_summary, &cfg, &theme, 1.5)
            .height()
            > 300);
        assert!(renderer.cjk_loaded);
        assert!(!renderer.char_slot_cache.is_empty());

        let sig1 = FluentRenderer::floating_render_sig(&snap_hover, &cfg, &theme, 1.5, false);
        let sig2 = FluentRenderer::floating_render_sig(&snap_hover, &cfg, &theme, 1.5, false);
        assert_eq!(sig1, sig2);

        // 无中文标签配置时允许空闲释放 CJK 字体并清理对应缓存
        renderer.release_cjk_if_idle(&cfg);
        assert!(!renderer.has_cjk_loaded());

        let mut custom_cfg = MonitorConfig::default();
        custom_cfg.taskbar_bg_mode = "auto".into();
        custom_cfg.display_slots = vec![
            "net_up".into(),
            "net_down".into(),
            "gpu".into(),
            "mem".into(),
        ];
        custom_cfg.metric_labels.insert("gpu".into(), "显卡".into());
        custom_cfg.metric_labels.insert("mem".into(), "内存".into());
        let cw = renderer.measure_taskbar_logical_width(&custom_cfg, 44.0);
        assert!(renderer
            .render_taskbar_strip_into(&snap_hover, &custom_cfg, &theme, cw, 44.0, 1.5)
            .width()
            > 260);
        assert!(renderer
            .render_floating_into(&snap_hover, &custom_cfg, &theme, 1.5)
            .width()
            > 280);

        let p_ball_dark = renderer.render_floating_ball_into(&snap_hover, &custom_cfg, &theme, 2.0);
        assert_eq!(p_ball_dark.width(), 136);
        assert_eq!(p_ball_dark.height(), 136);
        let light_theme = RuntimeTheme {
            mode: "light".into(),
            material: "mica".into(),
            accent: "#0B66C3".into(),
        };
        let p_ball_light =
            renderer.render_floating_ball_into(&snap_hover, &custom_cfg, &light_theme, 2.0);
        assert_eq!(p_ball_light.width(), 136);
        assert_eq!(p_ball_light.height(), 136);
    }

    #[test]
    fn speed_format_matches_frontend() {
        assert_eq!(FluentRenderer::format_speed(512, "bytes"), "512 B/s");
        assert_eq!(FluentRenderer::format_speed(1536, "bytes"), "1.50 KB/s");
        assert_eq!(FluentRenderer::format_speed(12 * 1024, "bytes"), "12.0 KB/s");
        assert_eq!(FluentRenderer::format_speed(120 * 1024, "bytes"), "120 KB/s");
    }
}
