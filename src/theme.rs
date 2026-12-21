//! 主题：配色、跟随系统深浅色、强调色、字号、窗口不透明度
//!
//! 所有界面颜色都从 `theme::get()` 取，不要在界面代码里写死颜色。
//! 内置 13 个主题；「跟随系统」时按 macOS 的外观在一个浅色主题和一个深色主题之间切换。

use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, FontId, Rounding, Stroke, Vec2, Visuals};

use crate::config::Config;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    /// 窗口背景
    pub bg: Color32,
    /// 卡片、侧边栏、输入框
    pub surface: Color32,
    /// 按钮、悬停
    pub surface2: Color32,
    pub border: Color32,
    /// 正文
    pub text: Color32,
    /// 次要文字（副标题、说明）
    pub text_dim: Color32,
    /// 更弱的文字（快捷键提示、占位符）
    pub text_faint: Color32,
    pub accent: Color32,
    /// 强调色上面的文字
    pub on_accent: Color32,
    /// 列表选中行的背景
    pub selection: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const fn rgba(v: u32, a: u8) -> Color32 {
    // 预乘透明度（Color32 内部格式）
    let r = ((v >> 16) & 0xff) * a as u32 / 255;
    let g = ((v >> 8) & 0xff) * a as u32 / 255;
    let b = (v & 0xff) * a as u32 / 255;
    Color32::from_rgba_premultiplied(r as u8, g as u8, b as u8, a)
}

#[allow(clippy::too_many_arguments)]
const fn theme(
    id: &'static str,
    name: &'static str,
    dark: bool,
    bg: u32,
    surface: u32,
    surface2: u32,
    border: u32,
    text: u32,
    text_dim: u32,
    text_faint: u32,
    accent: u32,
    on_accent: u32,
    selection: Color32,
    success: u32,
    warning: u32,
    danger: u32,
) -> Theme {
    Theme {
        id,
        name,
        dark,
        bg: hex(bg),
        surface: hex(surface),
        surface2: hex(surface2),
        border: hex(border),
        text: hex(text),
        text_dim: hex(text_dim),
        text_faint: hex(text_faint),
        accent: hex(accent),
        on_accent: hex(on_accent),
        selection,
        success: hex(success),
        warning: hex(warning),
        danger: hex(danger),
    }
}

pub const PRESETS: &[Theme] = &[
    theme("dark", "默认深色", true, 0x1C1C21, 0x25252C, 0x2F2F38, 0x3A3A45, 0xEDEDF2, 0xA9ABB6, 0x7D808C, 0x4F8EF7, 0xFFFFFF, rgba(0xFFFFFF, 26), 0x5BC98C, 0xF2B14C, 0xFF6B60),
    theme("light", "默认浅色", false, 0xF6F6F8, 0xFFFFFF, 0xECEDF1, 0xD8DAE0, 0x1D1D22, 0x555A66, 0x878B96, 0x2F6FEB, 0xFFFFFF, rgba(0x2F6FEB, 30), 0x1E9E5A, 0xB7700A, 0xD93A30),
    theme("graphite", "石墨", true, 0x18181A, 0x222224, 0x2C2C2F, 0x3A3A3E, 0xF2F2F2, 0xB0B0B4, 0x828286, 0x9A9AA0, 0x111111, rgba(0xFFFFFF, 30), 0x6CC68E, 0xE8B04E, 0xF0675C),
    theme("nord", "北欧 Nord", true, 0x2E3440, 0x3B4252, 0x434C5E, 0x4C566A, 0xECEFF4, 0xC4CBD8, 0x8B95A8, 0x88C0D0, 0x2E3440, rgba(0x88C0D0, 40), 0xA3BE8C, 0xEBCB8B, 0xBF616A),
    theme("dracula", "德古拉 Dracula", true, 0x282A36, 0x323443, 0x3E4155, 0x4B4F66, 0xF8F8F2, 0xC6C9DD, 0x8D93B8, 0xBD93F9, 0x1E1F29, rgba(0xBD93F9, 46), 0x50FA7B, 0xF1FA8C, 0xFF5555),
    theme("one_dark", "One Dark", true, 0x21252B, 0x282C34, 0x2F343E, 0x3B4049, 0xE2E5EA, 0xABB2BF, 0x7F848E, 0x61AFEF, 0x1B1E23, rgba(0x61AFEF, 40), 0x98C379, 0xE5C07B, 0xE06C75),
    theme("catppuccin_mocha", "猫布奇诺 摩卡", true, 0x1E1E2E, 0x282839, 0x313244, 0x45475A, 0xCDD6F4, 0xA6ADC8, 0x7F849C, 0xCBA6F7, 0x1E1E2E, rgba(0xCBA6F7, 44), 0xA6E3A1, 0xF9E2AF, 0xF38BA8),
    theme("solarized_dark", "Solarized 深色", true, 0x002B36, 0x073642, 0x0D4352, 0x1C5260, 0xEEE8D5, 0xA9B7B8, 0x73898D, 0x2AA198, 0x002B36, rgba(0x2AA198, 50), 0x859900, 0xB58900, 0xDC322F),
    theme("forest", "竹林", true, 0x1A221E, 0x222D27, 0x2B3831, 0x37483F, 0xE6EFE9, 0xA9BDB1, 0x7C9186, 0x5FB88A, 0x10201A, rgba(0x5FB88A, 44), 0x7CCB8F, 0xE2B85C, 0xE87063),
    theme("github_light", "GitHub 浅色", false, 0xF6F8FA, 0xFFFFFF, 0xEAEEF2, 0xD0D7DE, 0x1F2328, 0x59636E, 0x818B98, 0x0969DA, 0xFFFFFF, rgba(0x0969DA, 28), 0x1A7F37, 0x9A6700, 0xCF222E),
    theme("catppuccin_latte", "猫布奇诺 拿铁", false, 0xEFF1F5, 0xFBFBFD, 0xE6E9EF, 0xCCD0DA, 0x4C4F69, 0x5C5F77, 0x8C8FA1, 0x8839EF, 0xFFFFFF, rgba(0x8839EF, 30), 0x40A02B, 0xDF8E1D, 0xD20F39),
    theme("solarized_light", "Solarized 浅色", false, 0xFDF6E3, 0xFFFCF2, 0xEEE8D5, 0xDDD6C1, 0x073642, 0x586E75, 0x93A1A1, 0x268BD2, 0xFFFFFF, rgba(0x268BD2, 34), 0x859900, 0xB58900, 0xDC322F),
    theme("sakura", "樱花", false, 0xFFF5F7, 0xFFFFFF, 0xFBE6EC, 0xF0CFD9, 0x3A2A30, 0x76565F, 0xA6858F, 0xE05A87, 0xFFFFFF, rgba(0xE05A87, 30), 0x2E9E62, 0xC77A12, 0xD93A3A),
    theme("high_contrast", "高对比度", true, 0x000000, 0x111111, 0x222222, 0x8A8A8A, 0xFFFFFF, 0xE6E6E6, 0xC8C8C8, 0xFFD400, 0x000000, rgba(0xFFD400, 70), 0x4CFF8F, 0xFFD400, 0xFF5C5C),
];

/// 强调色预设：(名称, 颜色)
pub const ACCENTS: &[(&str, u32)] = &[
    ("蓝", 0x3B82F6),
    ("紫", 0x8B5CF6),
    ("粉", 0xEC4899),
    ("红", 0xEF4444),
    ("橙", 0xF97316),
    ("黄", 0xEAB308),
    ("绿", 0x22C55E),
    ("青", 0x14B8A6),
    ("石墨", 0x8E8E93),
];

/// 字号：(名称, 缩放)
pub const FONT_SCALES: &[(&str, f32)] = &[("小", 0.92), ("标准", 1.0), ("大", 1.1), ("特大", 1.22)];

pub fn find(id: &str) -> Option<&'static Theme> {
    PRESETS.iter().find(|t| t.id == id)
}

pub fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    u32::from_str_radix(h, 16).ok().map(hex)
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

/// 亮度（0~1）
fn luminance(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

fn with_accent(mut t: Theme, accent: Color32) -> Theme {
    t.accent = accent;
    t.on_accent = if luminance(accent) > 0.62 { hex(0x111111) } else { Color32::WHITE };
    let a = if t.dark { 46 } else { 32 };
    t.selection = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), a);
    t
}

/// 带透明度的颜色（用于窗口背景）
pub fn alpha(c: Color32, a: f32) -> Color32 {
    let a = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// 两个颜色混合（t = 0 是 a，1 是 b）
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

// ───────────────────────── 当前主题 ─────────────────────────

#[derive(Clone, Copy, PartialEq)]
struct Active {
    theme: Theme,
    scale: f32,
    opacity: f32,
}

static CURRENT: RwLock<Active> = RwLock::new(Active {
    theme: PRESETS[0],
    scale: 1.0,
    opacity: 0.98,
});

/// 当前主题（所有界面颜色从这里取）
pub fn get() -> Theme {
    CURRENT.read().map(|a| a.theme).unwrap_or(PRESETS[0])
}

/// 设置窗口的字号缩放
pub fn scale() -> f32 {
    CURRENT.read().map(|a| a.scale).unwrap_or(1.0)
}

/// 主窗口背景不透明度
pub fn opacity() -> f32 {
    CURRENT.read().map(|a| a.opacity).unwrap_or(0.98)
}

static SYSTEM_DARK: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// macOS 当前是不是深色外观（缓存 1.5 秒）
pub fn system_dark() -> bool {
    let mut g = SYSTEM_DARK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = *g {
        if t.elapsed() < Duration::from_millis(1500) {
            return v;
        }
    }
    let v = crate::platform::system_is_dark();
    *g = Some((Instant::now(), v));
    v
}

pub fn is_system(cfg: &Config) -> bool {
    cfg.theme.trim().is_empty() || cfg.theme == "system"
}

/// 按配置算出要用的主题
pub fn resolve(cfg: &Config) -> Theme {
    let id = if is_system(cfg) {
        if system_dark() {
            cfg.theme_dark.as_str()
        } else {
            cfg.theme_light.as_str()
        }
    } else {
        cfg.theme.as_str()
    };
    let base = *find(id).unwrap_or(if is_system(cfg) && !system_dark() { &PRESETS[1] } else { &PRESETS[0] });
    match parse_hex(&cfg.accent_color) {
        Some(c) => with_accent(base, c),
        None => base,
    }
}

/// 配置里的主题和当前用的不一样就切换。每帧调用，开销很小
pub fn sync(ctx: &egui::Context, cfg: &Config) {
    let want = Active {
        theme: resolve(cfg),
        scale: cfg.font_scale.clamp(0.8, 1.4),
        opacity: cfg.window_opacity.clamp(0.7, 1.0),
    };
    let cur = CURRENT.read().map(|a| *a).ok();
    if cur == Some(want) {
        return;
    }
    if let Ok(mut a) = CURRENT.write() {
        *a = want;
    }
    apply_style(ctx, &want.theme, want.scale);
}

fn apply_style(ctx: &egui::Context, t: &Theme, scale: f32) {
    ctx.set_visuals(visuals(t));
    ctx.style_mut(|s| {
        let f = |size: f32| FontId::proportional(size * scale);
        s.text_styles.insert(egui::TextStyle::Body, f(14.5));
        s.text_styles.insert(egui::TextStyle::Button, f(14.0));
        s.text_styles.insert(egui::TextStyle::Heading, f(18.0));
        s.text_styles.insert(egui::TextStyle::Small, f(12.5));
        s.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(13.0 * scale));
        s.spacing.interact_size.y = 26.0 * scale.max(1.0);
        s.spacing.button_padding = Vec2::new(12.0, 5.0);
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.icon_width = 16.0;
        s.spacing.icon_spacing = 6.0;
    });
    ctx.request_repaint();
}

fn visuals(t: &Theme) -> Visuals {
    let mut v = if t.dark { Visuals::dark() } else { Visuals::light() };
    let r = Rounding::same(6.0);
    let hover = mix(t.surface2, t.text, if t.dark { 0.08 } else { 0.06 });

    v.panel_fill = t.bg;
    v.window_fill = t.surface;
    v.window_stroke = Stroke::new(1.0_f32, t.border);
    v.window_rounding = Rounding::same(10.0);
    v.extreme_bg_color = if t.dark { mix(t.bg, Color32::BLACK, 0.25) } else { t.surface };
    v.faint_bg_color = mix(t.surface, t.surface2, 0.5);
    v.code_bg_color = t.surface2;
    v.hyperlink_color = t.accent;
    v.warn_fg_color = t.warning;
    v.error_fg_color = t.danger;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), if t.dark { 90 } else { 70 });
    v.selection.stroke = Stroke::new(1.0_f32, t.text);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = t.surface;
    w.noninteractive.weak_bg_fill = t.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, t.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, t.text);
    w.noninteractive.rounding = r;

    w.inactive.bg_fill = t.surface2;
    w.inactive.weak_bg_fill = t.surface2;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, t.border);
    w.inactive.fg_stroke = Stroke::new(1.0_f32, t.text);
    w.inactive.rounding = r;

    w.hovered.bg_fill = hover;
    w.hovered.weak_bg_fill = hover;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, t.accent);
    w.hovered.fg_stroke = Stroke::new(1.5_f32, t.text);
    w.hovered.rounding = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = t.accent;
    w.active.weak_bg_fill = t.accent;
    w.active.bg_stroke = Stroke::new(1.0_f32, t.accent);
    w.active.fg_stroke = Stroke::new(1.5_f32, t.on_accent);
    w.active.rounding = r;
    w.active.expansion = 0.0;

    w.open = w.hovered;
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_unique_and_readable() {
        let mut ids: Vec<&str> = PRESETS.iter().map(|t| t.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
        // 正文和背景的亮度差要足够大（可读性）
        for t in PRESETS {
            let d = (luminance(t.text) - luminance(t.bg)).abs();
            assert!(d > 0.55, "{} 正文对比度太低：{d}", t.id);
            let d2 = (luminance(t.text_dim) - luminance(t.surface)).abs();
            assert!(d2 > 0.3, "{} 次要文字对比度太低：{d2}", t.id);
            assert_eq!(t.dark, luminance(t.bg) < 0.5, "{} 深浅标记不对", t.id);
        }
    }

    #[test]
    fn hex_roundtrip() {
        let c = parse_hex("#3b82f6").unwrap();
        assert_eq!(to_hex(c), "#3B82F6");
        assert!(parse_hex("xyz").is_none());
        let t = with_accent(PRESETS[0], hex(0xEAB308));
        assert_eq!(t.on_accent, hex(0x111111));
    }
}
