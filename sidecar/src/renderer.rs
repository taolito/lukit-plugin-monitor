use std::fs;
use std::path::Path;

use fontdue::{Font, FontSettings};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

use crate::config::{MonitorConfig, RuntimeTheme, TrafficHistory};
use crate::metrics::MetricsSnapshot;


pub const FLOATING_BALL_LOGICAL_SIZE: f32 = 68.0;

enum SlotPrefix {
    ArrowUp,
    ArrowDown,
    Text(String),
}

struct ResolvedSlot {
    prefix: SlotPrefix,
    value: String,
    accent: (u8, u8, u8, u8),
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

pub struct FluentRenderer {
    font: Option<Font>,
    mono_font: Option<Font>,
    cjk_font: Option<Font>,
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
        let cjk_font = load_first_font(&[
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\msyh.ttf",
            "C:\\Windows\\Fonts\\simhei.ttf",
            "/System/Library/Fonts/PingFang.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        ]);
        Self {
            font,
            mono_font,
            cjk_font,
        }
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

    pub fn format_speed(bps: u64, unit: &str) -> String {
        let (val, suffix) = if unit == "bits" {
            let bits = (bps as f64) * 8.0;
            if bits >= 1_000_000_000.0 {
                (bits / 1_000_000_000.0, "Gb/s")
            } else if bits >= 1_000_000.0 {
                (bits / 1_000_000.0, "Mb/s")
            } else if bits >= 1_000.0 {
                (bits / 1_000.0, "Kb/s")
            } else {
                (bits, "b/s")
            }
        } else {
            let b = bps as f64;
            if b >= 1_073_741_824.0 {
                (b / 1_073_741_824.0, "GB/s")
            } else if b >= 1_048_576.0 {
                (b / 1_048_576.0, "MB/s")
            } else if b >= 1_024.0 {
                (b / 1_024.0, "KB/s")
            } else {
                (b, "B/s")
            }
        };
        if val >= 100.0 {
            format!("{val:.0} {suffix}")
        } else if val >= 10.0 {
            format!("{val:.1} {suffix}")
        } else {
            format!("{val:.2} {suffix}")
        }
    }

    /// 悬浮球极简网速格式化（去掉 /s 与空格，控制在 2–5 字符以内，确保圆球内排版清爽不溢出）
    pub fn format_speed_compact(bps: u64, unit: &str) -> String {
        let (val, suffix) = if unit == "bits" {
            let bits = (bps as f64) * 8.0;
            if bits >= 1_000_000_000.0 {
                (bits / 1_000_000_000.0, "G")
            } else if bits >= 1_000_000.0 {
                (bits / 1_000_000.0, "M")
            } else if bits >= 1_000.0 {
                (bits / 1_000.0, "K")
            } else {
                (bits, "b")
            }
        } else {
            let b = bps as f64;
            if b >= 1_073_741_824.0 {
                (b / 1_073_741_824.0, "G")
            } else if b >= 1_048_576.0 {
                (b / 1_048_576.0, "M")
            } else if b >= 1_024.0 {
                (b / 1_024.0, "K")
            } else {
                (b, "B")
            }
        };
        if suffix == "B" || suffix == "b" || val >= 10.0 {
            format!("{val:.0}{suffix}")
        } else {
            format!("{val:.1}{suffix}")
        }
    }

    fn resolve_slot(
        &self,
        key: &str,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        text_primary: (u8, u8, u8, u8),
        up_color: (u8, u8, u8, u8),
        down_color: (u8, u8, u8, u8),
        warn_color: (u8, u8, u8, u8),
        danger_color: (u8, u8, u8, u8),
        prefer_neutral_text: bool,
    ) -> ResolvedSlot {
        let custom = config
            .metric_labels
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());

        let prefix = match key {
            "net_up" => match custom {
                Some(t) => SlotPrefix::Text(t.to_string()),
                None => SlotPrefix::ArrowUp,
            },
            "net_down" => match custom {
                Some(t) => SlotPrefix::Text(t.to_string()),
                None => SlotPrefix::ArrowDown,
            },
            _ => SlotPrefix::Text(custom.unwrap_or_else(|| default_slot_label(key)).to_string()),
        };

        let base_up = if prefer_neutral_text { text_primary } else { up_color };
        let base_down = if prefer_neutral_text { text_primary } else { down_color };

        match key {
            "net_up" => ResolvedSlot {
                prefix,
                value: Self::format_speed(snap.net_tx_bps, &config.speed_unit),
                accent: text_primary,
                ratio: None,
            },
            "net_down" => ResolvedSlot {
                prefix,
                value: Self::format_speed(snap.net_rx_bps, &config.speed_unit),
                accent: text_primary,
                ratio: None,
            },
            "cpu" => {
                let pct = snap.cpu_usage.round() as u32;
                let accent = if snap.cpu_usage >= config.cpu_alert_threshold {
                    danger_color
                } else if snap.cpu_usage >= 75.0 {
                    warn_color
                } else {
                    base_up
                };
                ResolvedSlot {
                    prefix,
                    value: format!("{pct}%"),
                    accent,
                    ratio: Some((snap.cpu_usage / 100.0).clamp(0.0, 1.0)),
                }
            }
            "mem" => {
                let pct = snap.mem_usage.round() as u32;
                let accent = if snap.mem_usage >= config.mem_alert_threshold {
                    danger_color
                } else if snap.mem_usage >= 80.0 {
                    warn_color
                } else {
                    base_down
                };
                ResolvedSlot {
                    prefix,
                    value: format!("{pct}%"),
                    accent,
                    ratio: Some((snap.mem_usage / 100.0).clamp(0.0, 1.0)),
                }
            }
            "gpu" => {
                let (val, accent, ratio) = if let Some(g) = snap.gpu_usage {
                    let pct = g.round() as u32;
                    let c = if g >= 90.0 {
                        danger_color
                    } else if g >= 75.0 {
                        warn_color
                    } else {
                        base_up
                    };
                    (format!("{pct}%"), c, Some((g / 100.0).clamp(0.0, 1.0)))
                } else {
                    ("--%".to_string(), text_primary, Some(0.0))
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
                let accent = if pct_f >= 90.0 {
                    danger_color
                } else if pct_f >= 80.0 {
                    warn_color
                } else {
                    base_down
                };
                ResolvedSlot {
                    prefix,
                    value: format!("{pct}%"),
                    accent,
                    ratio: Some((pct_f / 100.0).clamp(0.0, 1.0)),
                }
            }
            "disk_io" => {
                let total_bps = snap.disk_read_bps.saturating_add(snap.disk_write_bps);
                ResolvedSlot {
                    prefix,
                    value: Self::format_speed(total_bps, "bytes"),
                    accent: text_primary,
                    ratio: None,
                }
            }
            "cpu_temp" => {
                let (val, accent, ratio) = if let Some(t) = snap.cpu_temp_c {
                    let c = if t >= config.temp_alert_threshold {
                        danger_color
                    } else if t >= 75.0 {
                        warn_color
                    } else {
                        base_up
                    };
                    (format!("{:.0}°C", t), c, Some((t / 100.0).clamp(0.0, 1.0)))
                } else {
                    ("--°C".to_string(), text_primary, None)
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
                value: "--".to_string(),
                accent: text_primary,
                ratio: None,
            },
        }
    }

    fn measure_prefix_px(&self, prefix: &SlotPrefix, label_fs: f32, arrow_r: f32, s: f32) -> f32 {
        match prefix {
            SlotPrefix::ArrowUp | SlotPrefix::ArrowDown => arrow_r * 2.0 + 1.5 * s,
            SlotPrefix::Text(t) => self.measure_text(t, label_fs, false),
        }
    }

    fn draw_prefix(
        &self,
        pixmap: &mut Pixmap,
        prefix: &SlotPrefix,
        x: f32,
        cy: f32,
        label_fs: f32,
        arrow_r: f32,
        arrow_w: f32,
        text_muted: (u8, u8, u8, u8),
        up_color: (u8, u8, u8, u8),
        down_color: (u8, u8, u8, u8),
    ) {
        match prefix {
            SlotPrefix::ArrowUp => {
                draw_arrow_up(pixmap, x + arrow_r, cy, arrow_r, rgba_to_color(up_color), arrow_w);
            }
            SlotPrefix::ArrowDown => {
                draw_arrow_down(pixmap, x + arrow_r, cy, arrow_r, rgba_to_color(down_color), arrow_w);
            }
            SlotPrefix::Text(t) => {
                self.draw_text(pixmap, t, x, cy - label_fs * 0.46, label_fs, text_muted, false);
            }
        }
    }

    fn is_wide_value_metric(key: &str) -> bool {
        matches!(key, "net_up" | "net_down" | "disk_io")
    }

    /// 根据当前任务栏布局与自定义前缀文字，动态计算最紧凑且不裁切的逻辑宽度
    #[allow(dead_code)]
    pub fn measure_taskbar_logical_width(&self, config: &MonitorConfig, logical_h: f32) -> f32 {
        let label_fs = (logical_h * 0.28).clamp(10.6, 12.4);
        let arrow_r = label_fs * 0.30;
        let prefix_w = |idx: usize| -> f32 {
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
        };
        let val_w = |idx: usize| -> f32 {
            if Self::is_wide_value_metric(slot_key(config, idx)) {
                72.0
            } else {
                34.0
            }
        };

        let left_pw = prefix_w(0).max(prefix_w(1));
        let left_vw = val_w(0).max(val_w(1));
        let left_col = (left_pw + 5.5 + left_vw).max(80.0);

        let right_pw = prefix_w(2).max(prefix_w(3));
        let right_vw = val_w(2).max(val_w(3));
        let right_col = (right_pw + 8.0 + right_vw).max(66.0);

        match config.taskbar_layout.as_str() {
            "net_only" => (8.5 + left_col + 8.5).clamp(96.0, 170.0),
            "horizontal" => {
                let s0 = prefix_w(0) + 5.0 + val_w(0);
                let s1 = prefix_w(1) + 5.0 + val_w(1);
                let s2 = prefix_w(2) + 5.0 + val_w(2);
                let s3 = prefix_w(3) + 5.0 + val_w(3);
                (10.0 + s0 + 10.0 + s1 + 18.0 + s2 + 12.0 + s3 + 10.0).clamp(280.0, 460.0)
            }
            _ => (8.5 + left_col + 18.0 + right_col + 8.5).clamp(168.0, 268.0),
        }
    }

    /// 渲染 Fluent 2 桌面悬浮窗（返回预乘 RGBA8888 Pixmap）
    pub fn render_floating(
        &self,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let (logical_w, logical_h): (f32, f32) = match config.floating_layout.as_str() {
            "horizontal" => {
                let w = self.measure_taskbar_logical_width(
                    &MonitorConfig {
                        taskbar_layout: "horizontal".to_string(),
                        ..config.clone()
                    },
                    42.0,
                );
                ((w + 10.0).clamp(320.0, 460.0), 42.0)
            }
            "detailed" => (256.0, 146.0),
            _ => {
                let label_fs = 11.6f32;
                let arrow_r = label_fs * 0.30;
                let pw = |idx: usize| -> f32 {
                    let k = slot_key(config, idx);
                    let c = config.metric_labels.get(k).map(|s| s.trim()).filter(|s| !s.is_empty());
                    match (k, c) {
                        ("net_up" | "net_down", None) => arrow_r * 2.0 + 1.5,
                        (_, Some(t)) => self.measure_text(t, label_fs, false),
                        (_, None) => self.measure_text(default_slot_label(k), label_fs, false),
                    }
                };
                let left_pw = pw(0).max(pw(1));
                let left_vw = if Self::is_wide_value_metric(slot_key(config, 0))
                    || Self::is_wide_value_metric(slot_key(config, 1))
                {
                    72.0
                } else {
                    38.0
                };
                let right_pw = pw(2).max(pw(3));
                let right_vw = if Self::is_wide_value_metric(slot_key(config, 2))
                    || Self::is_wide_value_metric(slot_key(config, 3))
                {
                    72.0
                } else {
                    38.0
                };
                let left_col = (left_pw + 6.0 + left_vw).max(80.0);
                let right_col = (right_pw + 12.0 + right_vw).max(90.0);
                ((12.0 + left_col + 20.0 + right_col + 12.0).clamp(210.0, 310.0), 78.0)
            }
        };
        let pw = (logical_w * s).round().max(32.0) as u32;
        let ph = (logical_h * s).round().max(24.0) as u32;
        let mut pixmap = Pixmap::new(pw, ph).unwrap_or_else(|| Pixmap::new(196, 68).unwrap());

        let is_light = theme.mode == "light";
        let alpha = (config.opacity.clamp(0.35, 1.0) * 255.0).round() as u8;
        let bg = if is_light {
            Color::from_rgba8(244, 245, 247, alpha)
        } else {
            Color::from_rgba8(32, 33, 37, alpha)
        };
        let sub_card = if is_light {
            Color::from_rgba8(255, 255, 255, ((alpha as f32) * 0.72).round() as u8)
        } else {
            Color::from_rgba8(255, 255, 255, 11)
        };
        let border = if is_light {
            Color::from_rgba8(15, 23, 42, 26)
        } else {
            Color::from_rgba8(255, 255, 255, 26)
        };
        let highlight = if is_light {
            Color::from_rgba8(255, 255, 255, 200)
        } else {
            Color::from_rgba8(255, 255, 255, 34)
        };
        let divider = if is_light {
            Color::from_rgba8(15, 23, 42, 20)
        } else {
            Color::from_rgba8(255, 255, 255, 20)
        };
        let text_primary = if is_light {
            (15, 23, 42, 248)
        } else {
            (243, 244, 246, 250)
        };
        let text_muted = if is_light {
            (100, 116, 139, 230)
        } else {
            (161, 168, 181, 225)
        };
        let up_color = if is_light {
            (11, 102, 195, 255)
        } else {
            (104, 198, 248, 255)
        };
        let down_color = if is_light {
            (5, 150, 105, 255)
        } else {
            (52, 211, 153, 255)
        };
        let warn_color = if is_light {
            (217, 119, 6, 255)
        } else {
            (251, 191, 36, 255)
        };
        let danger_color = if is_light {
            (220, 38, 38, 255)
        } else {
            (248, 113, 113, 255)
        };
        let track_color = if is_light {
            Color::from_rgba8(15, 23, 42, 20)
        } else {
            Color::from_rgba8(255, 255, 255, 22)
        };

        let radius = if config.floating_layout == "horizontal" {
            10.0 * s
        } else {
            12.0 * s
        };

        // Fluent 2 Mica 外框 + 1px 描边 + 顶部微高光
        draw_rounded_rect(
            &mut pixmap,
            1.0 * s,
            1.0 * s,
            (logical_w - 2.0) * s,
            (logical_h - 2.0) * s,
            radius,
            bg,
            Some((border, 1.0 * s)),
        );
        draw_hline(
            &mut pixmap,
            radius,
            2.0 * s,
            (logical_w * s) - radius,
            highlight,
            1.0 * s,
        );

        let s0 = self.resolve_slot(slot_key(config, 0), snap, config, text_primary, up_color, down_color, warn_color, danger_color, false);
        let s1 = self.resolve_slot(slot_key(config, 1), snap, config, text_primary, up_color, down_color, warn_color, danger_color, false);
        let s2 = self.resolve_slot(slot_key(config, 2), snap, config, text_primary, up_color, down_color, warn_color, danger_color, false);
        let s3 = self.resolve_slot(slot_key(config, 3), snap, config, text_primary, up_color, down_color, warn_color, danger_color, false);

        match config.floating_layout.as_str() {
            "horizontal" => {
                let fs = 12.6 * s;
                let label_fs = 11.4 * s;
                let cy = (logical_h * 0.5) * s;
                let ty = cy - fs * 0.46;
                let ar = label_fs * 0.30;
                let aw = 1.35 * s;

                let mut x = 12.0 * s;
                for (idx, slot) in [&s0, &s1].iter().enumerate() {
                    let pw = self.measure_prefix_px(&slot.prefix, label_fs, ar, s);
                    self.draw_prefix(&mut pixmap, &slot.prefix, x, cy, label_fs, ar, aw, text_muted, up_color, down_color);
                    let vx = x + pw + 5.0 * s;
                    self.draw_text(&mut pixmap, &slot.value, vx, ty, fs, slot.accent, true);
                    let vw = if Self::is_wide_value_metric(slot_key(config, idx)) { 70.0 * s } else { 36.0 * s };
                    x = vx + vw + 10.0 * s;
                }

                draw_vline(&mut pixmap, x, 10.0 * s, 32.0 * s, divider, 1.0 * s);
                x += 10.0 * s;

                for (offset, slot) in [&s2, &s3].iter().enumerate() {
                    let pw = self.measure_prefix_px(&slot.prefix, label_fs, ar, s);
                    self.draw_prefix(&mut pixmap, &slot.prefix, x, cy, label_fs, ar, aw, text_muted, up_color, down_color);
                    let vx = x + pw + 5.5 * s;
                    self.draw_text(&mut pixmap, &slot.value, vx, ty, fs, slot.accent, true);
                    let vw = if Self::is_wide_value_metric(slot_key(config, 2 + offset)) { 70.0 * s } else { 36.0 * s };
                    x = vx + vw + 10.0 * s;
                }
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
                        &mut pixmap,
                        bx,
                        10.0 * s,
                        114.0 * s,
                        30.0 * s,
                        8.0 * s,
                        sub_card,
                        Some((divider, 1.0 * s)),
                    );
                    let pw = self.measure_prefix_px(&slot.prefix, label_fs, ar, s);
                    self.draw_prefix(&mut pixmap, &slot.prefix, bx + 9.0 * s, pill_cy, label_fs, ar, aw, text_muted, up_color, down_color);
                    self.draw_text(&mut pixmap, &slot.value, bx + 9.0 * s + pw + 5.0 * s, pill_ty, fs, slot.accent, true);
                }

                let p2_w = self.measure_prefix_px(&s2.prefix, label_fs, ar, s);
                let p3_w = self.measure_prefix_px(&s3.prefix, label_fs, ar, s);
                let max_pw = p2_w.max(p3_w).max(28.0 * s);
                let bar_x = 12.0 * s + max_pw + 8.0 * s;
                let val_right = 244.0 * s;
                let bar_w = (val_right - bar_x - 42.0 * s).max(60.0 * s);

                for (slot, row_cy, fallback_col) in [(&s2, 56.0 * s, up_color), (&s3, 79.0 * s, down_color)] {
                    self.draw_prefix(&mut pixmap, &slot.prefix, 12.0 * s, row_cy, label_fs, ar, aw, text_muted, up_color, down_color);
                    let bar_col = if slot.accent == text_primary { fallback_col } else { slot.accent };
                    draw_progress_bar(
                        &mut pixmap,
                        bar_x,
                        row_cy - 2.75 * s,
                        bar_w,
                        5.5 * s,
                        slot.ratio.unwrap_or(0.0),
                        track_color,
                        rgba_to_color(bar_col),
                    );
                    self.draw_text_right(&mut pixmap, &slot.value, val_right, row_cy - (12.4 * s) * 0.46, 12.4 * s, text_primary, true);
                }

                draw_rounded_rect(
                    &mut pixmap,
                    10.0 * s,
                    98.0 * s,
                    236.0 * s,
                    38.0 * s,
                    8.0 * s,
                    sub_card,
                    Some((divider, 1.0 * s)),
                );
                draw_sparkline(
                    &mut pixmap,
                    14.0 * s,
                    102.0 * s,
                    228.0 * s,
                    30.0 * s,
                    &snap.history,
                    Color::from_rgba8(up_color.0, up_color.1, up_color.2, 225),
                    Color::from_rgba8(up_color.0, up_color.1, up_color.2, 40),
                    1.5 * s,
                );
                if let Some(temp) = snap.cpu_temp_c {
                    self.draw_text_right(
                        &mut pixmap,
                        &format!("{:.0}°C", temp),
                        238.0 * s,
                        102.0 * s,
                        11.2 * s,
                        warn_color,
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
                let left_pw = p0_w.max(p1_w);
                let left_vx = left_x + left_pw + 5.5 * s;
                let left_vw = if Self::is_wide_value_metric(slot_key(config, 0))
                    || Self::is_wide_value_metric(slot_key(config, 1))
                {
                    72.0 * s
                } else {
                    38.0 * s
                };

                let r1_cy = 24.5 * s;
                let r2_cy = 53.5 * s;

                self.draw_prefix(&mut pixmap, &s0.prefix, left_x, r1_cy, label_fs, ar, aw, text_muted, up_color, down_color);
                self.draw_text(&mut pixmap, &s0.value, left_vx, r1_cy - fs * 0.46, fs, s0.accent, true);

                self.draw_prefix(&mut pixmap, &s1.prefix, left_x, r2_cy, label_fs, ar, aw, text_muted, up_color, down_color);
                self.draw_text(&mut pixmap, &s1.value, left_vx, r2_cy - fs * 0.46, fs, s1.accent, true);

                let div_x = (left_vx + left_vw + 8.0 * s).min((logical_w - 102.0) * s);
                draw_vline(&mut pixmap, div_x, 14.0 * s, 64.0 * s, divider, 1.0 * s);

                let right_x = div_x + 10.0 * s;
                let right_end = (logical_w - 12.0) * s;
                let bar_w = (right_end - right_x).max(60.0 * s);

                let bar1_cy = 20.5 * s;
                self.draw_prefix(&mut pixmap, &s2.prefix, right_x, bar1_cy, label_fs, ar, aw, text_muted, up_color, down_color);
                self.draw_text_right(&mut pixmap, &s2.value, right_end, bar1_cy - pct_fs * 0.46, pct_fs, s2.accent, true);
                draw_progress_bar(
                    &mut pixmap,
                    right_x,
                    30.0 * s,
                    bar_w,
                    3.6 * s,
                    s2.ratio.unwrap_or(0.0),
                    track_color,
                    rgba_to_color(if s2.accent == text_primary { up_color } else { s2.accent }),
                );

                let bar2_cy = 50.0 * s;
                self.draw_prefix(&mut pixmap, &s3.prefix, right_x, bar2_cy, label_fs, ar, aw, text_muted, up_color, down_color);
                self.draw_text_right(&mut pixmap, &s3.value, right_end, bar2_cy - pct_fs * 0.46, pct_fs, s3.accent, true);
                draw_progress_bar(
                    &mut pixmap,
                    right_x,
                    59.5 * s,
                    bar_w,
                    3.6 * s,
                    s3.ratio.unwrap_or(0.0),
                    track_color,
                    rgba_to_color(if s3.accent == text_primary { down_color } else { s3.accent }),
                );
            }
        }

        pixmap
    }

    /// 渲染靠边停靠模式下的圆形悬浮球（上弧 CPU、下弧内存、中心精简上传/下载网速）
    #[allow(dead_code)]
    pub fn render_floating_ball(
        &self,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let logical_d = FLOATING_BALL_LOGICAL_SIZE;
        let dim = (logical_d * s).round().max(48.0) as u32;
        let mut pixmap = Pixmap::new(dim, dim).unwrap_or_else(|| Pixmap::new(68, 68).unwrap());

        let is_light = theme.mode == "light";
        let alpha = (config.opacity.clamp(0.35, 1.0) * 255.0).round() as u8;
        let bg = if is_light {
            Color::from_rgba8(245, 247, 250, alpha)
        } else {
            Color::from_rgba8(28, 30, 35, alpha)
        };
        let border = if is_light {
            Color::from_rgba8(15, 23, 42, 34)
        } else {
            Color::from_rgba8(255, 255, 255, 34)
        };
        let divider = if is_light {
            Color::from_rgba8(15, 23, 42, 22)
        } else {
            Color::from_rgba8(255, 255, 255, 24)
        };
        let track_color = if is_light {
            Color::from_rgba8(15, 23, 42, 26)
        } else {
            Color::from_rgba8(255, 255, 255, 28)
        };
        let text_primary = if is_light {
            (15, 23, 42, 250)
        } else {
            (243, 244, 246, 252)
        };
        let up_color = if is_light {
            (11, 102, 195, 255)
        } else {
            (104, 198, 248, 255)
        };
        let down_color = if is_light {
            (5, 150, 105, 255)
        } else {
            (52, 211, 153, 255)
        };
        let warn_color = if is_light {
            (217, 119, 6, 255)
        } else {
            (251, 191, 36, 255)
        };
        let danger_color = if is_light {
            (220, 38, 38, 255)
        } else {
            (248, 113, 113, 255)
        };

        let cx = dim as f32 * 0.5;
        let cy = dim as f32 * 0.5;
        let r_outer = (logical_d * 0.5 - 1.5) * s;

        // 1. 圆形半透明主体 + 1px 描边
        if let Some(circle) = PathBuilder::from_circle(cx, cy, r_outer) {
            let mut fill_paint = Paint::default();
            fill_paint.set_color(bg);
            fill_paint.anti_alias = true;
            pixmap.fill_path(&circle, &fill_paint, FillRule::Winding, Transform::identity(), None);

            let mut stroke_paint = Paint::default();
            stroke_paint.set_color(border);
            stroke_paint.anti_alias = true;
            let st = Stroke {
                width: 1.0 * s,
                ..Stroke::default()
            };
            pixmap.stroke_path(&circle, &stroke_paint, &st, Transform::identity(), None);
        }

        // 2. 上边缘圆弧进度条：CPU 占用（-150° -> -30°，自左向右）
        let r_arc = (logical_d * 0.5 - 5.4) * s;
        let arc_w = 3.2 * s;
        let cpu_ratio = (snap.cpu_usage / 100.0).clamp(0.0, 1.0);
        let cpu_color = if snap.cpu_usage >= config.cpu_alert_threshold {
            danger_color
        } else if snap.cpu_usage >= 75.0 {
            warn_color
        } else {
            up_color
        };
        draw_arc(&mut pixmap, cx, cy, r_arc, -148.0, -32.0, track_color, arc_w);
        if cpu_ratio > 0.005 {
            let sweep = (116.0 * cpu_ratio).max(3.5);
            draw_arc(
                &mut pixmap,
                cx,
                cy,
                r_arc,
                -148.0,
                -148.0 + sweep,
                rgba_to_color(cpu_color),
                arc_w,
            );
        }

        // 3. 下边缘圆弧进度条：内存占用（148° -> 32°，自左向右）
        let mem_ratio = (snap.mem_usage / 100.0).clamp(0.0, 1.0);
        let mem_color = if snap.mem_usage >= config.mem_alert_threshold {
            danger_color
        } else if snap.mem_usage >= 80.0 {
            warn_color
        } else {
            down_color
        };
        draw_arc(&mut pixmap, cx, cy, r_arc, 148.0, 32.0, track_color, arc_w);
        if mem_ratio > 0.005 {
            let sweep = (116.0 * mem_ratio).max(3.5);
            draw_arc(
                &mut pixmap,
                cx,
                cy,
                r_arc,
                148.0,
                148.0 - sweep,
                rgba_to_color(mem_color),
                arc_w,
            );
        }

        // 4. 中心微弱分隔线
        draw_hline(
            &mut pixmap,
            cx - 14.0 * s,
            cy,
            cx + 14.0 * s,
            divider,
            0.8 * s,
        );

        // 5. 中心上下精简网速文字（上行 ↑ / 下行 ↓）
        let up_text = Self::format_speed_compact(snap.net_tx_bps, &config.speed_unit);
        let down_text = Self::format_speed_compact(snap.net_rx_bps, &config.speed_unit);
        let speed_fs = 10.6 * s;
        let ar = 2.5 * s;
        let aw = (1.35 * s).max(1.2);
        let gap = 2.6 * s;

        let up_w = self.measure_text(&up_text, speed_fs, true);
        let up_group_w = ar * 2.0 + gap + up_w;
        let up_gx = cx - up_group_w * 0.5;
        let up_cy = cy - 8.4 * s;
        draw_arrow_up(&mut pixmap, up_gx + ar, up_cy, ar, rgba_to_color(up_color), aw);
        self.draw_text(
            &mut pixmap,
            &up_text,
            up_gx + ar * 2.0 + gap,
            up_cy - speed_fs * 0.48,
            speed_fs,
            text_primary,
            true,
        );

        let down_w = self.measure_text(&down_text, speed_fs, true);
        let down_group_w = ar * 2.0 + gap + down_w;
        let down_gx = cx - down_group_w * 0.5;
        let down_cy = cy + 8.6 * s;
        draw_arrow_down(&mut pixmap, down_gx + ar, down_cy, ar, rgba_to_color(down_color), aw);
        self.draw_text(
            &mut pixmap,
            &down_text,
            down_gx + ar * 2.0 + gap,
            down_cy - speed_fs * 0.48,
            speed_fs,
            text_primary,
            true,
        );

        pixmap
    }

    /// 渲染 Fluent 2 任务栏超紧凑双行监控条（箭头与 CPU/MEM 等高、紧贴网速数值）
    #[allow(dead_code)]
    pub fn render_taskbar_strip(
        &self,
        snap: &MetricsSnapshot,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        logical_w: f32,
        logical_h: f32,
        scale: f32,
    ) -> Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let pw = (logical_w * s).round().max(110.0) as u32;
        let ph = (logical_h * s).round().max(24.0) as u32;
        let mut pixmap = Pixmap::new(pw, ph).unwrap_or_else(|| Pixmap::new(168, 36).unwrap());

        let is_light = theme.mode == "light";
        let text_primary = if is_light {
            (15, 23, 42, 250)
        } else {
            (243, 244, 246, 252)
        };
        let text_muted = if is_light {
            (71, 85, 105, 225)
        } else {
            (174, 182, 196, 220)
        };
        let up_color = if is_light {
            (11, 102, 195, 255)
        } else {
            (104, 198, 248, 255)
        };
        let down_color = if is_light {
            (5, 150, 105, 255)
        } else {
            (52, 211, 153, 255)
        };
        let warn_color = if is_light {
            (217, 119, 6, 255)
        } else {
            (251, 191, 36, 255)
        };
        let danger_color = if is_light {
            (220, 38, 38, 255)
        } else {
            (248, 113, 113, 255)
        };
        let divider = if is_light {
            Color::from_rgba8(15, 23, 42, 32)
        } else {
            Color::from_rgba8(255, 255, 255, 34)
        };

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
                    let bdr = if is_light {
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
                let bg = if is_light {
                    Color::from_rgba8(244, 245, 247, alpha)
                } else {
                    Color::from_rgba8(32, 33, 37, alpha)
                };
                let border = if is_light {
                    Color::from_rgba8(15, 23, 42, 24)
                } else {
                    Color::from_rgba8(255, 255, 255, 26)
                };
                let hi = if is_light {
                    Color::from_rgba8(255, 255, 255, 160)
                } else {
                    Color::from_rgba8(255, 255, 255, 28)
                };
                (true, bg, border, hi)
            }
        };

        if draw_bg {
            let rad = 7.0 * s;
            draw_rounded_rect(
                &mut pixmap,
                0.5 * s,
                0.5 * s,
                (logical_w - 1.0) * s,
                (logical_h - 1.0) * s,
                rad,
                bg_color,
                Some((border_color, 1.0 * s)),
            );
            draw_hline(
                &mut pixmap,
                rad,
                1.5 * s,
                (logical_w * s) - rad,
                highlight_color,
                1.0 * s,
            );
        } else {
            // 透明模式下填充 alpha=1（肉眼完全不可见），确保 Win32 UpdateLayeredWindow 整块区域可响应悬停与右键点击
            let rad = 7.0 * s;
            draw_rounded_rect(
                &mut pixmap,
                0.0,
                0.0,
                logical_w * s,
                logical_h * s,
                rad,
                Color::from_rgba8(0, 0, 0, 1),
                None,
            );
        }

        let s0 = self.resolve_slot(slot_key(config, 0), snap, config, text_primary, up_color, down_color, warn_color, danger_color, true);
        let s1 = self.resolve_slot(slot_key(config, 1), snap, config, text_primary, up_color, down_color, warn_color, danger_color, true);
        let s2 = self.resolve_slot(slot_key(config, 2), snap, config, text_primary, up_color, down_color, warn_color, danger_color, true);
        let s3 = self.resolve_slot(slot_key(config, 3), snap, config, text_primary, up_color, down_color, warn_color, danger_color, true);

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

                self.draw_prefix(&mut pixmap, &s0.prefix, left_x, row1_cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                self.draw_text(&mut pixmap, &s0.value, val_x, row1_cy - fs * 0.46, fs, s0.accent, true);

                self.draw_prefix(&mut pixmap, &s1.prefix, left_x, row2_cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                self.draw_text(&mut pixmap, &s1.value, val_x, row2_cy - fs * 0.46, fs, s1.accent, true);
            }
            "horizontal" => {
                let fs = (logical_h * 0.305).clamp(11.6, 13.4) * s;
                let label_fs = (logical_h * 0.27).clamp(10.4, 11.8) * s;
                let cy = (logical_h * s) * 0.5;
                let ty = cy - fs * 0.46;
                let arrow_r = label_fs * 0.30;
                let arrow_w = 1.35 * s;

                let mut x = 10.0 * s;
                for (idx, slot) in [&s0, &s1].iter().enumerate() {
                    let pw = self.measure_prefix_px(&slot.prefix, label_fs, arrow_r, s);
                    self.draw_prefix(&mut pixmap, &slot.prefix, x, cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                    let vx = x + pw + 5.0 * s;
                    self.draw_text(&mut pixmap, &slot.value, vx, ty, fs, slot.accent, true);
                    let vw = if Self::is_wide_value_metric(slot_key(config, idx)) { 70.0 * s } else { 34.0 * s };
                    x = vx + vw + 10.0 * s;
                }

                draw_vline(&mut pixmap, x, cy - 8.5 * s, cy + 8.5 * s, divider, 1.0 * s);
                x += 10.0 * s;

                for (offset, slot) in [&s2, &s3].iter().enumerate() {
                    let pw = self.measure_prefix_px(&slot.prefix, label_fs, arrow_r, s);
                    self.draw_prefix(&mut pixmap, &slot.prefix, x, cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                    let vx = x + pw + 5.0 * s;
                    self.draw_text(&mut pixmap, &slot.value, vx, ty, fs, slot.accent, true);
                    let vw = if Self::is_wide_value_metric(slot_key(config, 2 + offset)) { 70.0 * s } else { 34.0 * s };
                    x = vx + vw + 10.0 * s;
                }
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

                self.draw_prefix(&mut pixmap, &s0.prefix, left_x, row1_cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                self.draw_text(&mut pixmap, &s0.value, left_val_x, row1_cy - fs * 0.46, fs, s0.accent, true);

                self.draw_prefix(&mut pixmap, &s1.prefix, left_x, row2_cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                self.draw_text(&mut pixmap, &s1.value, left_val_x, row2_cy - fs * 0.46, fs, s1.accent, true);

                let p2_w = self.measure_prefix_px(&s2.prefix, label_fs, arrow_r, s);
                let p3_w = self.measure_prefix_px(&s3.prefix, label_fs, arrow_r, s);
                let right_pw = p2_w.max(p3_w);
                let right_vw = if Self::is_wide_value_metric(slot_key(config, 2))
                    || Self::is_wide_value_metric(slot_key(config, 3))
                {
                    72.0 * s
                } else {
                    34.0 * s
                };
                let right_col_need = right_pw + 8.0 * s + right_vw;
                let div_x_px = ((logical_w - 8.5) * s - right_col_need - 9.0 * s)
                    .max(left_val_x + 70.0 * s);

                let div_half = (row_step * 0.5) + (fs * 0.36);
                draw_vline(
                    &mut pixmap,
                    div_x_px,
                    (mid_y - div_half).max(4.0 * s),
                    (mid_y + div_half).min((logical_h - 4.0) * s),
                    divider,
                    1.0 * s,
                );

                let stat_x = div_x_px + 9.0 * s;
                let stat_right = (logical_w - 8.5) * s;

                self.draw_prefix(&mut pixmap, &s2.prefix, stat_x, row1_cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                self.draw_text_right(&mut pixmap, &s2.value, stat_right, row1_cy - fs * 0.46, fs, s2.accent, true);

                self.draw_prefix(&mut pixmap, &s3.prefix, stat_x, row2_cy, label_fs, arrow_r, arrow_w, text_muted, up_color, down_color);
                self.draw_text_right(&mut pixmap, &s3.value, stat_right, row2_cy - fs * 0.46, fs, s3.accent, true);
            }
        }

        pixmap
    }

    /// 渲染原生 Fluent 2 鼠标悬停详情弹卡（0 WebView 内存，展示网卡/累计流量/负载/Top3进程）
    #[allow(dead_code)]
    pub fn render_hover_card(
        &self,
        snap: &MetricsSnapshot,
        traffic: &TrafficHistory,
        config: &MonitorConfig,
        theme: &RuntimeTheme,
        scale: f32,
    ) -> Pixmap {
        let s = scale.clamp(1.0, 3.0);
        let logical_w = 276.0f32;
        let logical_h = 224.0f32;
        let pw = (logical_w * s).round() as u32;
        let ph = (logical_h * s).round() as u32;
        let mut pixmap = Pixmap::new(pw, ph).unwrap_or_else(|| Pixmap::new(276, 224).unwrap());

        let is_light = theme.mode == "light";
        let bg = if is_light {
            Color::from_rgba8(248, 249, 251, 248)
        } else {
            Color::from_rgba8(28, 30, 34, 248)
        };
        let sub_card = if is_light {
            Color::from_rgba8(255, 255, 255, 215)
        } else {
            Color::from_rgba8(255, 255, 255, 11)
        };
        let border = if is_light {
            Color::from_rgba8(15, 23, 42, 32)
        } else {
            Color::from_rgba8(255, 255, 255, 30)
        };
        let highlight = if is_light {
            Color::from_rgba8(255, 255, 255, 220)
        } else {
            Color::from_rgba8(255, 255, 255, 36)
        };
        let divider = if is_light {
            Color::from_rgba8(15, 23, 42, 22)
        } else {
            Color::from_rgba8(255, 255, 255, 22)
        };
        let text_primary = if is_light {
            (15, 23, 42, 252)
        } else {
            (243, 244, 246, 252)
        };
        let text_muted = if is_light {
            (100, 116, 139, 235)
        } else {
            (156, 163, 175, 230)
        };
        let up_color = if is_light {
            (11, 102, 195, 255)
        } else {
            (104, 198, 248, 255)
        };
        let down_color = if is_light {
            (5, 150, 105, 255)
        } else {
            (52, 211, 153, 255)
        };
        let warn_color = if is_light {
            (217, 119, 6, 255)
        } else {
            (251, 191, 36, 255)
        };
        let danger_color = if is_light {
            (220, 38, 38, 255)
        } else {
            (248, 113, 113, 255)
        };
        let track_color = if is_light {
            Color::from_rgba8(15, 23, 42, 22)
        } else {
            Color::from_rgba8(255, 255, 255, 24)
        };
        let pill_bg = if is_light {
            Color::from_rgba8(11, 102, 195, 24)
        } else {
            Color::from_rgba8(104, 198, 248, 30)
        };

        // 外层 Fluent 2 卡片
        let radius = 10.0 * s;
        draw_rounded_rect(
            &mut pixmap,
            0.5 * s,
            0.5 * s,
            (logical_w - 1.0) * s,
            (logical_h - 1.0) * s,
            radius,
            bg,
            Some((border, 1.0 * s)),
        );
        draw_hline(&mut pixmap, radius, 1.5 * s, (logical_w * s) - radius, highlight, 1.0 * s);

        // 1. 顶部：当前活跃网卡 + 模式胶囊（自动/汇总/手动）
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
        self.draw_text(&mut pixmap, &iface_title, 14.0 * s, 12.0 * s, title_fs, text_primary, false);

        // 右上角模式标签胶囊
        let badge_w = 36.0 * s;
        let badge_h = 18.0 * s;
        let badge_x = (logical_w - 14.0) * s - badge_w;
        draw_rounded_rect(&mut pixmap, badge_x, 10.5 * s, badge_w, badge_h, 5.0 * s, pill_bg, None);
        let bw = self.measure_text(mode_badge, sub_fs, false);
        self.draw_text(
            &mut pixmap,
            mode_badge,
            badge_x + (badge_w - bw) * 0.5,
            13.8 * s,
            sub_fs,
            up_color,
            false,
        );

        // 2. 网速与累计流量子卡片
        draw_rounded_rect(
            &mut pixmap,
            12.0 * s,
            34.0 * s,
            (logical_w - 24.0) * s,
            52.0 * s,
            8.0 * s,
            sub_card,
            Some((divider, 1.0 * s)),
        );
        let up_str = Self::format_speed(snap.net_tx_bps, &config.speed_unit);
        let down_str = Self::format_speed(snap.net_rx_bps, &config.speed_unit);
        let spd_fs = 12.2 * s;
        let ar = sub_fs * 0.30;
        let aw = 1.25 * s;

        let spd_cy = 48.0 * s;
        draw_arrow_up(&mut pixmap, 22.0 * s, spd_cy, ar, rgba_to_color(up_color), aw);
        self.draw_text(&mut pixmap, &up_str, 29.5 * s, spd_cy - spd_fs * 0.46, spd_fs, text_primary, true);

        draw_arrow_down(&mut pixmap, 146.0 * s, spd_cy, ar, rgba_to_color(down_color), aw);
        self.draw_text(&mut pixmap, &down_str, 153.5 * s, spd_cy - spd_fs * 0.46, spd_fs, text_primary, true);

        let today_str = format!(
            "今日 {} / {}",
            Self::format_bytes(traffic.today_rx),
            Self::format_bytes(traffic.today_tx)
        );
        let month_str = format!(
            "本月 {}",
            Self::format_bytes(traffic.month_rx.saturating_add(traffic.month_tx))
        );
        let meta_y = 66.5 * s;
        self.draw_text(&mut pixmap, &today_str, 20.0 * s, meta_y, 10.2 * s, text_muted, false);
        self.draw_text_right(&mut pixmap, &month_str, (logical_w - 20.0) * s, meta_y, 10.2 * s, text_muted, false);

        // 3. CPU + 温度 & 内存进度条
        let cpu_pct = snap.cpu_usage.round() as u32;
        let mem_pct = snap.mem_usage.round() as u32;
        let cpu_col = if snap.cpu_usage >= config.cpu_alert_threshold {
            danger_color
        } else if snap.cpu_usage >= 75.0 {
            warn_color
        } else {
            up_color
        };
        let mem_col = if snap.mem_usage >= config.mem_alert_threshold {
            danger_color
        } else if snap.mem_usage >= 80.0 {
            warn_color
        } else {
            down_color
        };

        let cpu_label = if let Some(t) = snap.cpu_temp_c {
            format!("CPU  {:.0}°C", t)
        } else {
            "CPU".to_string()
        };
        self.draw_text(&mut pixmap, &cpu_label, 14.0 * s, 96.0 * s, 10.8 * s, text_muted, false);
        self.draw_text_right(&mut pixmap, &format!("{cpu_pct}%"), (logical_w - 14.0) * s, 95.5 * s, 11.4 * s, text_primary, true);
        draw_progress_bar(
            &mut pixmap,
            14.0 * s,
            111.5 * s,
            (logical_w - 28.0) * s,
            4.2 * s,
            (snap.cpu_usage / 100.0).clamp(0.0, 1.0),
            track_color,
            rgba_to_color(cpu_col),
        );

        let mem_used_gb = (snap.mem_used_bytes as f64) / 1_073_741_824.0;
        let mem_total_gb = (snap.mem_total_bytes as f64) / 1_073_741_824.0;
        let mem_label = format!("MEM  {mem_used_gb:.1} / {mem_total_gb:.0} GB");
        self.draw_text(&mut pixmap, &mem_label, 14.0 * s, 122.0 * s, 10.8 * s, text_muted, false);
        self.draw_text_right(&mut pixmap, &format!("{mem_pct}%"), (logical_w - 14.0) * s, 121.5 * s, 11.4 * s, text_primary, true);
        draw_progress_bar(
            &mut pixmap,
            14.0 * s,
            137.5 * s,
            (logical_w - 28.0) * s,
            4.2 * s,
            (snap.mem_usage / 100.0).clamp(0.0, 1.0),
            track_color,
            rgba_to_color(mem_col),
        );

        // 4. 分隔线 + Top 3 进程占用
        draw_hline(&mut pixmap, 14.0 * s, 150.0 * s, (logical_w - 14.0) * s, divider, 1.0 * s);
        self.draw_text(&mut pixmap, "高负载进程 Top 3", 14.0 * s, 156.0 * s, 10.2 * s, text_muted, false);
        self.draw_text_right(&mut pixmap, "右键可切网卡", (logical_w - 14.0) * s, 156.0 * s, 9.8 * s, text_muted, false);

        for (idx, proc_item) in snap.top_processes.iter().take(3).enumerate() {
            let py = (173.0 + (idx as f32) * 15.5) * s;
            let pname = truncate_chars(&proc_item.name, 19);
            self.draw_text(&mut pixmap, &pname, 14.0 * s, py, 10.6 * s, text_primary, false);
            let mem_mb = (proc_item.memory_bytes as f64) / 1_048_576.0;
            let stat = format!("{:.1}%  {:.0}M", proc_item.cpu_percent, mem_mb);
            self.draw_text_right(&mut pixmap, &stat, (logical_w - 14.0) * s, py, 10.4 * s, text_muted, true);
        }

        pixmap
    }

    fn pick_font_for_char(&self, ch: char, mono: bool) -> Option<&Font> {
        let primary = if mono {
            self.mono_font.as_ref().or(self.font.as_ref())
        } else {
            self.font.as_ref().or(self.mono_font.as_ref())
        };
        if let Some(f) = primary {
            if f.lookup_glyph_index(ch) != 0 {
                return Some(f);
            }
        }
        if let Some(cjk) = self.cjk_font.as_ref() {
            if cjk.lookup_glyph_index(ch) != 0 {
                return Some(cjk);
            }
        }
        primary.or(self.cjk_font.as_ref())
    }

    fn measure_text(&self, text: &str, px_size: f32, mono: bool) -> f32 {
        text.chars()
            .map(|ch| {
                if let Some(font) = self.pick_font_for_char(ch, mono) {
                    font.metrics(ch, px_size).advance_width
                } else {
                    px_size * 0.62
                }
            })
            .sum()
    }

    fn draw_text_right(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        right_x: f32,
        y: f32,
        px_size: f32,
        rgba: (u8, u8, u8, u8),
        mono: bool,
    ) {
        let w = self.measure_text(text, px_size, mono);
        self.draw_text(pixmap, text, right_x - w, y, px_size, rgba, mono);
    }

    fn draw_text(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        y: f32,
        px_size: f32,
        rgba: (u8, u8, u8, u8),
        mono: bool,
    ) {
        if self.font.is_some() || self.mono_font.is_some() || self.cjk_font.is_some() {
            let mut cursor_x = x;
            let baseline = y + px_size * 0.82;
            let pw = pixmap.width() as i32;
            let ph = pixmap.height() as i32;
            let pixels = pixmap.data_mut();

            for ch in text.chars() {
                let Some(font) = self.pick_font_for_char(ch, mono) else {
                    cursor_x += px_size * 0.62;
                    continue;
                };
                let (metrics, bitmap) = font.rasterize(ch, px_size);
                let gx0 = (cursor_x + metrics.xmin as f32).round() as i32;
                let gy0 = (baseline - metrics.height as f32 - metrics.ymin as f32).round() as i32;

                for row in 0..metrics.height {
                    let py = gy0 + row as i32;
                    if py < 0 || py >= ph {
                        continue;
                    }
                    for col in 0..metrics.width {
                        let px = gx0 + col as i32;
                        if px < 0 || px >= pw {
                            continue;
                        }
                        let cov = bitmap[row * metrics.width + col];
                        if cov == 0 {
                            continue;
                        }
                        let idx = ((py * pw + px) * 4) as usize;
                        blend_premul_pixel(&mut pixels[idx..idx + 4], rgba, cov);
                    }
                }
                cursor_x += metrics.advance_width;
            }
            return;
        }

        // 无系统字体时的内置 5x7 矢量像素兜底
        let scale = (px_size / 8.0).max(1.0);
        let mut cx = x;
        for ch in text.chars() {
            draw_bitmap_char(pixmap, ch, cx, y, scale, rgba);
            cx += 6.0 * scale;
        }
    }
}

fn rgba_to_color(c: (u8, u8, u8, u8)) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, c.3)
}

fn blend_premul_pixel(dst: &mut [u8], rgba: (u8, u8, u8, u8), coverage: u8) {
    let sa = ((rgba.3 as u32 * coverage as u32) + 127) / 255;
    if sa == 0 {
        return;
    }
    let sr = ((rgba.0 as u32 * sa) + 127) / 255;
    let sg = ((rgba.1 as u32 * sa) + 127) / 255;
    let sb = ((rgba.2 as u32 * sa) + 127) / 255;
    let inv = 255 - sa;

    dst[0] = (sr + (dst[0] as u32 * inv) / 255).min(255) as u8;
    dst[1] = (sg + (dst[1] as u32 * inv) / 255).min(255) as u8;
    dst[2] = (sb + (dst[2] as u32 * inv) / 255).min(255) as u8;
    dst[3] = (sa + (dst[3] as u32 * inv) / 255).min(255) as u8;
}

fn load_first_font(candidates: &[&str]) -> Option<Font> {
    for path in candidates {
        if Path::new(path).exists() {
            if let Ok(bytes) = fs::read(path) {
                if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                    return Some(font);
                }
            }
        }
    }
    None
}

/// 绘制 Fluent 2 风格抗锯齿上传矢量箭头（↑）
fn draw_arrow_up(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    // 竖线
    pb.move_to(cx, cy + r);
    pb.line_to(cx, cy - r);
    // 箭头左翼与右翼
    pb.move_to(cx - r * 0.72, cy - r * 0.22);
    pb.line_to(cx, cy - r);
    pb.line_to(cx + r * 0.72, cy - r * 0.22);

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

/// 绘制 Fluent 2 风格抗锯齿下载矢量箭头（↓）
fn draw_arrow_down(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    // 竖线
    pb.move_to(cx, cy - r);
    pb.line_to(cx, cy + r);
    // 箭头左翼与右翼
    pb.move_to(cx - r * 0.72, cy + r * 0.22);
    pb.line_to(cx, cy + r);
    pb.line_to(cx + r * 0.72, cy + r * 0.22);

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
    if let Some(line) = line_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(stroke_color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: stroke_width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&line, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_bitmap_char(
    pixmap: &mut Pixmap,
    ch: char,
    x: f32,
    y: f32,
    scale: f32,
    rgba: (u8, u8, u8, u8),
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
    fn renders_floating_and_taskbar_pixmaps() {
        let renderer = FluentRenderer::new();
        let snap = MetricsSnapshot {
            timestamp_ms: 0,
            cpu_usage: 37.5,
            cpu_cores: vec![37.5],
            cpu_brand: "Test CPU".into(),
            mem_used_bytes: 8_000_000_000,
            mem_total_bytes: 16_000_000_000,
            mem_usage: 50.0,
            swap_used_bytes: 0,
            swap_total_bytes: 0,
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
            sensors: vec![],
            top_processes: vec![],
            history: vec![
                HistoryPoint { ts_ms: 1, cpu: 20.0, mem: 48.0, rx_bps: 1000, tx_bps: 500, disk_bps: 0 },
                HistoryPoint { ts_ms: 2, cpu: 37.5, mem: 50.0, rx_bps: 2000, tx_bps: 900, disk_bps: 0 },
            ],
            uptime_secs: 120,
        };
        let mut cfg = MonitorConfig::default();
        let theme = RuntimeTheme {
            mode: "dark".into(),
            material: "mica".into(),
            accent: "#68C6F8".into(),
        };

        let p1 = renderer.render_floating(&snap, &cfg, &theme, 1.5);
        assert!(p1.width() > 280 && p1.height() > 90);

        cfg.floating_layout = "detailed".into();
        let p2 = renderer.render_floating(&snap, &cfg, &theme, 1.5);
        assert!(p2.width() > 300 && p2.height() > 180);

        cfg.floating_layout = "horizontal".into();
        let p3 = renderer.render_floating(&snap, &cfg, &theme, 1.5);
        assert!(p3.width() > 400 && p3.height() > 45);

        let p4 = renderer.render_taskbar_strip(&snap, &cfg, &theme, 182.0, 44.0, 1.5);
        assert!(p4.width() > 260 && p4.height() > 60);

        let mut snap_hover = snap.clone();
        snap_hover.active_interface = "WLAN".into();
        snap_hover.top_processes = vec![
            crate::metrics::ProcessMetric { pid: 101, name: "chrome.exe".into(), cpu_percent: 14.2, memory_bytes: 820_000_000, disk_read_bps: 0, disk_write_bps: 0 },
            crate::metrics::ProcessMetric { pid: 202, name: "Code.exe".into(), cpu_percent: 8.6, memory_bytes: 640_000_000, disk_read_bps: 0, disk_write_bps: 0 },
            crate::metrics::ProcessMetric { pid: 303, name: "lukit.exe".into(), cpu_percent: 2.1, memory_bytes: 128_000_000, disk_read_bps: 0, disk_write_bps: 0 },
        ];
        let mut traffic = TrafficHistory::default();
        traffic.today_rx = 1_340_000_000;
        traffic.today_tx = 195_000_000;
        traffic.month_rx = 45_800_000_000;
        traffic.month_tx = 5_400_000_000;

        cfg.taskbar_bg_mode = "auto".into();
        cfg.taskbar_layout = "net_only".into();
        let p_net = renderer.render_taskbar_strip(&snap_hover, &cfg, &theme, 104.0, 44.0, 1.5);
        assert!(p_net.width() > 140);

        cfg.taskbar_layout = "horizontal".into();
        let p_hor = renderer.render_taskbar_strip(&snap_hover, &cfg, &theme, 324.0, 44.0, 1.5);
        assert!(p_hor.width() > 460);

        let p_hover = renderer.render_hover_card(&snap_hover, &traffic, &cfg, &theme, 1.5);
        assert!(p_hover.width() > 380 && p_hover.height() > 300);

        let mut custom_cfg = MonitorConfig::default();
        custom_cfg.taskbar_bg_mode = "auto".into();
        custom_cfg.display_slots = vec!["net_up".into(), "net_down".into(), "gpu".into(), "mem".into()];
        custom_cfg.metric_labels.insert("gpu".into(), "显卡".into());
        custom_cfg.metric_labels.insert("mem".into(), "内存".into());
        let cw = renderer.measure_taskbar_logical_width(&custom_cfg, 44.0);
        let p_custom_tb = renderer.render_taskbar_strip(&snap_hover, &custom_cfg, &theme, cw, 44.0, 1.5);
        let p_custom_fl = renderer.render_floating(&snap_hover, &custom_cfg, &theme, 1.5);
        assert!(p_custom_tb.width() > 260 && p_custom_tb.height() > 60);
        assert!(p_custom_fl.width() > 280 && p_custom_fl.height() > 90);

        let p_ball_dark = renderer.render_floating_ball(&snap_hover, &custom_cfg, &theme, 2.0);
        assert_eq!(p_ball_dark.width(), 136);
        assert_eq!(p_ball_dark.height(), 136);
        let light_theme = RuntimeTheme {
            mode: "light".into(),
            material: "mica".into(),
            accent: "#0B66C3".into(),
        };
        let p_ball_light = renderer.render_floating_ball(&snap_hover, &custom_cfg, &light_theme, 2.0);
        assert_eq!(p_ball_light.width(), 136);
        assert_eq!(p_ball_light.height(), 136);
    }
}
