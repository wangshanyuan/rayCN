//! 窗口管理：把某个应用的最前窗口移动 / 缩放到屏幕的指定区域。
//! 通过 AppleScript（System Events）实现，需要「辅助功能」权限。

use global_hotkey::hotkey::Code;

use crate::platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    Maximize,
    AlmostMaximize,
    Center,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    LeftThird,
    CenterThird,
    RightThird,
    LeftTwoThirds,
    RightTwoThirds,
}

pub struct LayoutInfo {
    pub layout: Layout,
    pub id: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
    /// 全局快捷键 Ctrl+Option+按键（按键, 显示名称）
    pub key: Option<(Code, &'static str)>,
}

pub const LAYOUTS: &[LayoutInfo] = &[
    LayoutInfo { layout: Layout::LeftHalf, id: "left", title: "左半屏", keywords: &["left half", "左边"], key: Some((Code::ArrowLeft, "←")) },
    LayoutInfo { layout: Layout::RightHalf, id: "right", title: "右半屏", keywords: &["right half", "右边"], key: Some((Code::ArrowRight, "→")) },
    LayoutInfo { layout: Layout::TopHalf, id: "top", title: "上半屏", keywords: &["top half", "上边"], key: Some((Code::ArrowUp, "↑")) },
    LayoutInfo { layout: Layout::BottomHalf, id: "bottom", title: "下半屏", keywords: &["bottom half", "下边"], key: Some((Code::ArrowDown, "↓")) },
    LayoutInfo { layout: Layout::Maximize, id: "max", title: "最大化", keywords: &["maximize", "全屏", "铺满"], key: Some((Code::Enter, "回车")) },
    LayoutInfo { layout: Layout::AlmostMaximize, id: "almost-max", title: "接近最大化", keywords: &["almost maximize", "90%"], key: None },
    LayoutInfo { layout: Layout::Center, id: "center", title: "窗口居中", keywords: &["center", "居中"], key: Some((Code::KeyC, "C")) },
    LayoutInfo { layout: Layout::TopLeft, id: "top-left", title: "左上角四分之一", keywords: &["top left", "左上"], key: Some((Code::KeyU, "U")) },
    LayoutInfo { layout: Layout::TopRight, id: "top-right", title: "右上角四分之一", keywords: &["top right", "右上"], key: Some((Code::KeyI, "I")) },
    LayoutInfo { layout: Layout::BottomLeft, id: "bottom-left", title: "左下角四分之一", keywords: &["bottom left", "左下"], key: Some((Code::KeyJ, "J")) },
    LayoutInfo { layout: Layout::BottomRight, id: "bottom-right", title: "右下角四分之一", keywords: &["bottom right", "右下"], key: Some((Code::KeyK, "K")) },
    LayoutInfo { layout: Layout::LeftThird, id: "left-third", title: "左三分之一", keywords: &["first third", "left third"], key: Some((Code::KeyD, "D")) },
    LayoutInfo { layout: Layout::CenterThird, id: "center-third", title: "中间三分之一", keywords: &["center third"], key: Some((Code::KeyF, "F")) },
    LayoutInfo { layout: Layout::RightThird, id: "right-third", title: "右三分之一", keywords: &["last third", "right third"], key: Some((Code::KeyG, "G")) },
    LayoutInfo { layout: Layout::LeftTwoThirds, id: "left-two-thirds", title: "左三分之二", keywords: &["first two thirds", "left two thirds"], key: Some((Code::KeyE, "E")) },
    LayoutInfo { layout: Layout::RightTwoThirds, id: "right-two-thirds", title: "右三分之二", keywords: &["last two thirds", "right two thirds"], key: Some((Code::KeyT, "T")) },
];

impl Layout {
    /// 在单位矩形中的位置 (x, y, 宽, 高)，原点在左上角
    pub fn unit_rect(self) -> (f64, f64, f64, f64) {
        const T: f64 = 1.0 / 3.0;
        match self {
            Layout::LeftHalf => (0.0, 0.0, 0.5, 1.0),
            Layout::RightHalf => (0.5, 0.0, 0.5, 1.0),
            Layout::TopHalf => (0.0, 0.0, 1.0, 0.5),
            Layout::BottomHalf => (0.0, 0.5, 1.0, 0.5),
            Layout::Maximize => (0.0, 0.0, 1.0, 1.0),
            Layout::AlmostMaximize => (0.05, 0.05, 0.9, 0.9),
            Layout::Center => (0.2, 0.2, 0.6, 0.6),
            Layout::TopLeft => (0.0, 0.0, 0.5, 0.5),
            Layout::TopRight => (0.5, 0.0, 0.5, 0.5),
            Layout::BottomLeft => (0.0, 0.5, 0.5, 0.5),
            Layout::BottomRight => (0.5, 0.5, 0.5, 0.5),
            Layout::LeftThird => (0.0, 0.0, T, 1.0),
            Layout::CenterThird => (T, 0.0, T, 1.0),
            Layout::RightThird => (2.0 * T, 0.0, T, 1.0),
            Layout::LeftTwoThirds => (0.0, 0.0, 2.0 * T, 1.0),
            Layout::RightTwoThirds => (T, 0.0, 2.0 * T, 1.0),
        }
    }
}

pub const ACCESSIBILITY_HINT: &str =
    "窗口管理 / 自动粘贴需要「辅助功能」权限：系统设置 → 隐私与安全性 → 辅助功能，添加 RayCN（用 cargo run 时添加终端）";

pub fn open_accessibility_settings() {
    platform::open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility");
}

/// 调整进程 `pid` 的最前窗口
pub fn apply(layout: Layout, pid: i32) -> Result<(), String> {
    if !platform::ax_trusted() {
        open_accessibility_settings();
        return Err(ACCESSIBILITY_HINT.to_string());
    }
    let (sx, sy, sw, sh) = platform::screen_visible_frame().ok_or("无法获取屏幕尺寸")?;

    let script = if layout == Layout::Center {
        // 居中：保持窗口大小，只移动位置
        let (sx, sy, sw, sh) = (sx.round() as i64, sy.round() as i64, sw.round() as i64, sh.round() as i64);
        format!(
            r#"tell application "System Events"
    tell window 1 of (first application process whose unix id is {pid})
        set {{ww, wh}} to size
        set position to {{{sx} + ({sw} - ww) div 2, {sy} + ({sh} - wh) div 2}}
    end tell
end tell"#
        )
    } else {
        let (ux, uy, uw, uh) = layout.unit_rect();
        let x = (sx + ux * sw).round() as i64;
        let y = (sy + uy * sh).round() as i64;
        let w = (uw * sw).round() as i64;
        let h = (uh * sh).round() as i64;
        // 先移动再缩放，再移动一次：避免窗口超出屏幕时尺寸被系统限制
        format!(
            r#"tell application "System Events"
    tell window 1 of (first application process whose unix id is {pid})
        set position to {{{x}, {y}}}
        set size to {{{w}, {h}}}
        set position to {{{x}, {y}}}
    end tell
end tell"#
        )
    };
    platform::osascript(&script);
    Ok(())
}
