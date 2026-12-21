//! 动作面板（Cmd+K）：选中结果的更多操作
//!
//! 打开：Cmd+K，或在结果上点右键。↑↓ 选择、回车执行、直接打字筛选（支持拼音）、Esc / Cmd+K 关闭。

use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, FontId, Sense, Stroke, Vec2};

use crate::matcher::{build_keys, Matcher};
use crate::model::{Action, Item};
use crate::theme;

const PANEL_W: f32 = 340.0;
const PANEL_MAX_H: f32 = 330.0;
const ROW_H: f32 = 30.0;

#[derive(Clone, Debug)]
pub enum PanelOp {
    /// 主操作（和回车一样）
    Primary,
    /// 次操作（和 Cmd+回车 一样）
    Secondary,
    /// 执行一个动作
    Run(Action),
    /// 置顶 / 取消置顶
    Pin,
    /// 设置别名和快捷键
    Customize,
    QuickLook(PathBuf),
    /// 把文件放进剪贴板
    CopyFiles(Vec<PathBuf>),
    /// 打开「用其他应用打开」子菜单
    OpenWithMenu(PathBuf),
    /// 子菜单返回
    Back,
}

#[derive(Clone, Debug)]
pub struct PanelAction {
    pub title: String,
    pub shortcut: String,
    pub op: PanelOp,
    /// 需要连按两次回车确认
    pub dangerous: bool,
    keys: Vec<String>,
}

impl PanelAction {
    pub fn new(title: impl Into<String>, shortcut: impl Into<String>, op: PanelOp) -> Self {
        let title = title.into();
        let keys = build_keys(&[title.as_str()]);
        Self {
            title,
            shortcut: shortcut.into(),
            op,
            dangerous: false,
            keys,
        }
    }

    pub fn danger(mut self) -> Self {
        self.dangerous = true;
        self
    }
}

pub fn run(a: Action) -> PanelOp {
    PanelOp::Run(a)
}

pub struct ActionPanel {
    /// 打开面板时选中的结果
    pub item: Item,
    pub title: String,
    actions: Vec<PanelAction>,
    /// 进入子菜单前的 (标题, 操作)
    base: Option<(String, Vec<PanelAction>)>,
    pub filter: String,
    /// 在筛选后列表里的位置
    pub selected: usize,
    /// 等待二次确认的操作（actions 里的序号）
    pub confirm: Option<usize>,
    pub scroll: bool,
}

impl ActionPanel {
    pub fn new(item: Item, actions: Vec<PanelAction>) -> Self {
        let title = item.title.clone();
        Self {
            item,
            title,
            actions,
            base: None,
            filter: String::new(),
            selected: 0,
            confirm: None,
            scroll: false,
        }
    }

    pub fn action(&self, i: usize) -> Option<&PanelAction> {
        self.actions.get(i)
    }

    /// 筛选后能看到的操作（actions 里的序号）
    pub fn visible(&self, matcher: &Matcher) -> Vec<usize> {
        let f = self.filter.trim();
        (0..self.actions.len())
            .filter(|&i| f.is_empty() || matcher.score(&self.actions[i].keys, f).is_some())
            .collect()
    }

    pub fn submenu(&mut self, title: impl Into<String>, actions: Vec<PanelAction>) {
        let old_title = std::mem::replace(&mut self.title, title.into());
        let old = std::mem::replace(&mut self.actions, actions);
        if self.base.is_none() {
            self.base = Some((old_title, old));
        }
        self.reset_cursor();
    }

    /// 从子菜单返回；不在子菜单里时返回 false
    pub fn back(&mut self) -> bool {
        match self.base.take() {
            Some((t, a)) => {
                self.title = t;
                self.actions = a;
                self.reset_cursor();
                true
            }
            None => false,
        }
    }

    fn reset_cursor(&mut self) {
        self.filter.clear();
        self.selected = 0;
        self.confirm = None;
        self.scroll = true;
    }

    /// 画在窗口右下角，返回被点击的操作（在筛选后列表里的位置）
    pub fn draw(&self, ctx: &egui::Context, visible: &[usize], bottom: f32) -> Option<usize> {
        let t = theme::get();
        let mut clicked = None;
        egui::Area::new(egui::Id::new("raycn-action-panel"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-12.0, -bottom))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(t.surface)
                    .rounding(10.0)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .inner_margin(egui::Margin::same(6.0))
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 6.0),
                        blur: 18.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(if t.dark { 120 } else { 40 }),
                    })
                    .show(ui, |ui| {
                        ui.set_width(PANEL_W);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        let (hr, _) = ui.allocate_exact_size(Vec2::new(PANEL_W, 24.0), Sense::hover());
                        ui.painter().text(
                            hr.left_center() + Vec2::new(8.0, 0.0),
                            Align2::LEFT_CENTER,
                            truncate(&self.title, 44),
                            FontId::proportional(12.0),
                            t.text_dim,
                        );

                        egui::ScrollArea::vertical()
                            .id_salt("raycn-panel-list")
                            .max_height(PANEL_MAX_H)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if visible.is_empty() {
                                    let (r, _) = ui.allocate_exact_size(Vec2::new(PANEL_W, ROW_H), Sense::hover());
                                    ui.painter().text(
                                        r.left_center() + Vec2::new(10.0, 0.0),
                                        Align2::LEFT_CENTER,
                                        "没有匹配的操作",
                                        FontId::proportional(13.5),
                                        t.text_faint,
                                    );
                                }
                                for (pos, &i) in visible.iter().enumerate() {
                                    let a = &self.actions[i];
                                    let (r, resp) = ui.allocate_exact_size(Vec2::new(PANEL_W, ROW_H), Sense::click());
                                    let p = ui.painter();
                                    if pos == self.selected {
                                        p.rect_filled(r.shrink2(Vec2::new(2.0, 1.0)), 6.0, t.selection);
                                        if self.scroll {
                                            resp.scroll_to_me(None);
                                        }
                                    }
                                    let confirming = self.confirm == Some(i);
                                    let (title, color) = if confirming {
                                        (format!("再按一次回车确认：{}", a.title), t.warning)
                                    } else if a.dangerous {
                                        (a.title.clone(), t.danger)
                                    } else {
                                        (a.title.clone(), t.text)
                                    };
                                    p.text(
                                        r.left_center() + Vec2::new(10.0, 0.0),
                                        Align2::LEFT_CENTER,
                                        truncate(&title, 36),
                                        FontId::proportional(14.0),
                                        color,
                                    );
                                    if !a.shortcut.is_empty() {
                                        p.text(
                                            r.right_center() - Vec2::new(10.0, 0.0),
                                            Align2::RIGHT_CENTER,
                                            &a.shortcut,
                                            FontId::proportional(11.5),
                                            t.text_faint,
                                        );
                                    }
                                    if resp.clicked() {
                                        clicked = Some(pos);
                                    }
                                }
                            });

                        let (fr, _) = ui.allocate_exact_size(Vec2::new(PANEL_W, 24.0), Sense::hover());
                        let p = ui.painter();
                        p.line_segment(
                            [fr.left_top() + Vec2::new(4.0, 2.0), fr.right_top() + Vec2::new(-4.0, 2.0)],
                            Stroke::new(1.0_f32, t.border),
                        );
                        let hint = if self.filter.is_empty() {
                            "输入以筛选 · 回车执行 · Esc 关闭".to_string()
                        } else {
                            format!("筛选：{}", self.filter)
                        };
                        p.text(
                            fr.left_center() + Vec2::new(8.0, 2.0),
                            Align2::LEFT_CENTER,
                            truncate(&hint, 44),
                            FontId::proportional(11.5),
                            t.text_faint,
                        );
                    });
            });
        clicked
    }
}

/// 按显示宽度截断（中文按 2 个宽度计）
fn truncate(s: &str, max_width: usize) -> String {
    let mut width = 0;
    let mut out = String::new();
    for c in s.chars() {
        let w = if c.is_ascii() { 1 } else { 2 };
        if width + w > max_width {
            out.push('…');
            return out;
        }
        width += w;
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    #[test]
    fn filtering_and_submenu() {
        let item = Item::new("x", "X", "", Kind::File, Action::Nothing);
        let mut p = ActionPanel::new(
            item,
            vec![
                PanelAction::new("复制路径", "", PanelOp::Primary),
                PanelAction::new("快速预览", "", PanelOp::Primary),
            ],
        );
        let m = Matcher::new();
        assert_eq!(p.visible(&m), vec![0, 1]);
        p.filter = "fz".into();
        assert_eq!(p.visible(&m), vec![0]);
        p.submenu("子菜单", vec![PanelAction::new("返回", "", PanelOp::Back)]);
        assert_eq!(p.visible(&m).len(), 1);
        assert!(p.back());
        assert_eq!(p.title, "X");
        assert!(!p.back());
    }
}
