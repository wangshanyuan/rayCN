//! 设置窗口：图形界面修改所有配置，保存后立即生效（不需要重启）
//!
//! 打开方式：Cmd+逗号、搜索「设置」、菜单栏图标 →「设置…」

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Align2, Color32, FontId, Key, Layout, Modifiers, RichText, Sense, Stroke, Vec2};
use global_hotkey::hotkey::{HotKey, Modifiers as HkModifiers};

use crate::ai::{self, AiCommand, AiProvider, AiSession, AskOptions, Phase as AiPhase};
use crate::config::{config_path, data_dir, Config};
use crate::custom::{self, ItemCustom, Quicklink};
use crate::matcher::{build_keys, Matcher};
use crate::snippets::{Snippet, SnippetText};
use crate::{dictation, keytap, platform, scripts, theme, web, window};

pub const SETTINGS_W: f32 = 1000.0;
pub const SETTINGS_H: f32 = 720.0;
const HEADER_H: f32 = 52.0;
const FOOTER_H: f32 = 58.0;
const NAV_W: f32 = 184.0;
const LIST_W: f32 = 190.0;

fn green() -> Color32 {
    theme::get().success
}
fn red() -> Color32 {
    theme::get().danger
}
fn orange() -> Color32 {
    theme::get().warning
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    General,
    Appearance,
    Hotkeys,
    Quicklinks,
    Custom,
    Ai,
    Knowledge,
    AiCommands,
    TranslateDictation,
    Snippets,
    Scripts,
    Clipboard,
    Files,
    Shell,
    Advanced,
}

impl Tab {
    const ALL: [Tab; 15] = [
        Tab::General,
        Tab::Appearance,
        Tab::Hotkeys,
        Tab::Quicklinks,
        Tab::Custom,
        Tab::Files,
        Tab::Ai,
        Tab::Knowledge,
        Tab::AiCommands,
        Tab::TranslateDictation,
        Tab::Snippets,
        Tab::Scripts,
        Tab::Clipboard,
        Tab::Shell,
        Tab::Advanced,
    ];

    /// 页面标题下面的说明
    fn desc(self) -> &'static str {
        match self {
            Tab::General => "唤起方式、窗口大小、搜索结果、默认搜索引擎、开机自启",
            Tab::Appearance => "主题配色、强调色、字号、窗口透明度，修改后立即预览",
            Tab::Hotkeys => "全局快捷键和窗口管理快捷键",
            Tab::Quicklinks => "常用网址、搜索模板、文件夹，输入「关键词 空格 内容」直接打开",
            Tab::Custom => "给应用、命令、链接等设置别名、置顶和专属快捷键",
            Tab::Ai => "添加大模型，填写 API Key，测试连接；对话和网络代理设置",
            Tab::Knowledge => "AI 回答时引用本地知识库（Obsidian 库、LLM Wiki、Markdown 笔记文件夹）",
            Tab::AiCommands => "用预设的提示词处理剪贴板里的文字",
            Tab::TranslateDictation => "用大模型翻译；截图识别文字（OCR）和截图翻译；用 macOS 本地语音识别听写",
            Tab::Snippets => "常用文本，输入关键词自动展开",
            Tab::Scripts => "兼容 Raycast Script Commands 的脚本",
            Tab::Clipboard => "剪贴板历史记录的内容和条数",
            Tab::Files => "文件索引、搜索范围、排序和缩略图",
            Tab::Shell => "在输入框里用 > 运行命令",
            Tab::Advanced => "配置文件、系统权限、恢复默认",
        }
    }

    /// 导航里这一页上面的分组标题
    fn group(self) -> Option<&'static str> {
        match self {
            Tab::General => Some("基本"),
            Tab::Quicklinks => Some("搜索"),
            Tab::Ai => Some("AI"),
            Tab::Snippets => Some("工具"),
            Tab::Advanced => Some("其他"),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tab::General => "通用",
            Tab::Appearance => "外观",
            Tab::Hotkeys => "快捷键",
            Tab::Quicklinks => "快捷链接",
            Tab::Custom => "别名与置顶",
            Tab::Ai => "AI 模型",
            Tab::Knowledge => "知识库",
            Tab::AiCommands => "AI 命令",
            Tab::TranslateDictation => "翻译 · OCR · 听写",
            Tab::Snippets => "文本片段",
            Tab::Scripts => "脚本命令",
            Tab::Clipboard => "剪贴板",
            Tab::Files => "文件搜索",
            Tab::Shell => "运行命令",
            Tab::Advanced => "高级",
        }
    }
}

pub enum Outcome {
    None,
    Save,
    SaveClose,
    Close,
}

/// 需要主程序处理的操作
pub enum Request {
    Rescan,
    ClearClipboard,
    RebuildIndex,
    ReloadScripts,
    /// 新建脚本（名称, 模式）
    NewScript(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HotkeyField {
    Main,
    Ai,
    Translate,
    Dictation,
    Ocr,
    OcrTranslate,
    /// 「别名与置顶」里第 N 项的快捷键
    Custom(usize),
}

/// 「别名与置顶」里可以选择的结果
pub struct Target {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: &'static str,
    keys: Vec<String>,
}

impl Target {
    pub fn new(id: String, title: String, subtitle: String, kind: &'static str) -> Self {
        let keys = build_keys(&[title.as_str()]);
        Self {
            id,
            title,
            subtitle,
            kind,
            keys,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct SnipDraft {
    name: String,
    keyword: String,
    text: String,
}

impl SnipDraft {
    fn from(s: &Snippet) -> Self {
        Self {
            name: s.name.clone(),
            keyword: s.keyword.clone(),
            text: s.text.joined(),
        }
    }

    fn to_snippet(&self) -> Snippet {
        let text = if self.text.contains('\n') {
            SnippetText::Lines(self.text.split('\n').map(String::from).collect())
        } else {
            SnippetText::One(self.text.clone())
        };
        Snippet {
            name: self.name.trim().to_string(),
            keyword: self.keyword.trim().to_string(),
            text,
        }
    }
}

pub struct SettingsUi {
    pub draft: Config,
    orig: Config,
    snips: Vec<SnipDraft>,
    orig_snips: Vec<SnipDraft>,
    tab: Tab,
    sel_provider: usize,
    sel_command: usize,
    sel_snippet: usize,
    show_key: bool,
    recording: Option<HotkeyField>,
    message: Option<(String, Color32)>,
    confirm_discard: bool,
    confirm_reset: bool,
    tester: AiSession,
    test_name: String,
    roots_text: String,
    exclude_text: String,
    kb_paths_text: String,
    kb_exclude_text: String,
    kb_test_query: String,
    kb_tester: crate::kb::KbSearcher,
    /// 文件索引状态（主程序每帧更新）
    pub index_status: String,
    /// 每个网络盘一行状态（主程序每帧更新）
    pub index_network: Vec<String>,
    args_text: String,
    requests: Vec<Request>,
    sel_link: usize,
    sel_custom: usize,
    /// 下一帧把右侧内容滚动到顶部
    scroll_top: bool,
    scripts_text: String,
    new_script_title: String,
    new_script_mode: String,
    /// 已加载的脚本：(名称, 模式, 路径)（主程序每帧更新）
    pub script_list: Vec<(String, String, String)>,
    pub script_warnings: Vec<String>,
    targets: Vec<Target>,
    pick_query: String,
    matcher: Matcher,
}

impl SettingsUi {
    /// `focus` = 打开「别名与置顶」页并选中这一项（没有就新建）：(id, 名称)
    pub fn new(cfg: &Config, snippets: &[Snippet], tab: Tab, targets: Vec<Target>, focus: Option<(String, String)>) -> Self {
        let snips: Vec<SnipDraft> = snippets.iter().map(SnipDraft::from).collect();
        let sel_provider = cfg.ai_providers.iter().position(|p| p.name == cfg.ai_default).unwrap_or(0);
        let mut draft = cfg.clone();
        let mut sel_custom = 0;
        let mut tab = tab;
        if let Some((id, title)) = focus {
            tab = Tab::Custom;
            sel_custom = match draft.item_custom.iter().position(|c| c.id == id) {
                Some(i) => i,
                None => {
                    draft.item_custom.push(ItemCustom {
                        id,
                        title,
                        ..Default::default()
                    });
                    draft.item_custom.len() - 1
                }
            };
        }
        // orig 用原来的配置：新建的空条目不算修改（保存时会自动去掉空条目）
        let mut orig = cfg.clone();
        orig.item_custom = draft.item_custom.clone();
        Self {
            draft,
            orig,
            orig_snips: snips.clone(),
            snips,
            tab,
            sel_provider,
            sel_command: 0,
            sel_snippet: 0,
            show_key: false,
            recording: None,
            message: None,
            confirm_discard: false,
            confirm_reset: false,
            tester: AiSession::new(),
            test_name: String::new(),
            roots_text: cfg.file_roots.join("\n"),
            exclude_text: cfg.file_exclude.join("\n"),
            kb_paths_text: cfg.kb_paths.join("\n"),
            kb_exclude_text: cfg.kb_exclude.join("\n"),
            kb_test_query: String::new(),
            kb_tester: crate::kb::KbSearcher::new(),
            index_status: String::new(),
            index_network: Vec::new(),
            args_text: cfg.shell_args.join(" "),
            requests: Vec::new(),
            sel_link: 0,
            sel_custom,
            scroll_top: false,
            scripts_text: cfg.script_dirs.join("\n"),
            new_script_title: String::new(),
            new_script_mode: "silent".into(),
            script_list: Vec::new(),
            script_warnings: Vec::new(),
            targets,
            pick_query: String::new(),
            matcher: Matcher::new(),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn snippet_list(&self) -> Vec<Snippet> {
        self.snips.iter().map(SnipDraft::to_snippet).collect()
    }

    pub fn snippets_changed(&self) -> bool {
        self.snips != self.orig_snips
    }

    pub fn set_message(&mut self, msg: impl Into<String>, error: bool) {
        self.message = Some((msg.into(), if error { red() } else { green() }));
    }

    pub fn mark_saved(&mut self, warning: Option<String>) {
        self.sync_text_fields();
        self.orig = self.draft.clone();
        self.orig_snips = self.snips.clone();
        self.confirm_discard = false;
        match warning {
            Some(w) => self.message = Some((format!("已保存，但：{w}"), orange())),
            None => self.set_message("已保存，立即生效", false),
        }
    }

    fn sync_text_fields(&mut self) {
        self.draft.file_roots = self
            .roots_text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        self.draft.shell_args = self.args_text.split_whitespace().map(String::from).collect();
        self.draft.script_dirs = self
            .scripts_text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        self.draft.file_exclude = self
            .exclude_text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        self.draft.kb_paths = lines_of(&self.kb_paths_text);
        self.draft.kb_exclude = lines_of(&self.kb_exclude_text);
    }

    pub fn is_dirty(&self) -> bool {
        let a = serde_json::to_string(&self.draft).unwrap_or_default();
        let b = serde_json::to_string(&self.orig).unwrap_or_default();
        a != b || self.snips != self.orig_snips
    }

    /// 保存前检查
    pub fn validate(&mut self) -> Result<(), String> {
        self.sync_text_fields();
        let d = &self.draft;

        let specs = [
            ("唤起快捷键", d.hotkey.clone(), true),
            ("AI 对话快捷键", d.ai_hotkey.clone(), false),
            ("翻译快捷键", d.translate_hotkey.clone(), false),
            ("听写快捷键", d.dictation_hotkey.clone(), false),
            ("截图识别文字快捷键", d.ocr_hotkey.clone(), false),
            ("截图翻译快捷键", d.ocr_translate_hotkey.clone(), false),
        ];
        let mut seen: Vec<(HotKey, String)> = Vec::new();
        for (label, spec, required) in specs {
            let s = spec.trim();
            if s.is_empty() {
                if required {
                    return Err(format!("{label}不能为空"));
                }
                continue;
            }
            let hk: HotKey = s
                .parse()
                .map_err(|_| format!("{label}「{s}」格式不对，例如 alt+space、ctrl+alt+a、cmd+shift+k"))?;
            if let Some((_, other)) = seen.iter().find(|(h, _)| *h == hk) {
                return Err(format!("{label}和{other}重复了"));
            }
            seen.push((hk, label.to_string()));
        }
        if d.window_hotkeys {
            for info in window::LAYOUTS {
                if let Some((code, key_label)) = info.key {
                    let hk = HotKey::new(Some(HkModifiers::CONTROL | HkModifiers::ALT), code);
                    if let Some((_, other)) = seen.iter().find(|(h, _)| *h == hk) {
                        return Err(format!("{other}和窗口管理快捷键 Ctrl+Option+{key_label}（{}）重复了", info.title));
                    }
                }
            }
        }

        let mut names: Vec<&str> = Vec::new();
        for p in &d.ai_providers {
            let n = p.name.trim();
            if n.is_empty() {
                return Err("有一个 AI 模型没有填写名称".into());
            }
            if names.contains(&n) {
                return Err(format!("AI 模型名称「{n}」重复了"));
            }
            names.push(n);
        }
        let mut cmd_names: Vec<&str> = Vec::new();
        for c in &d.ai_commands {
            let n = c.name.trim();
            if n.is_empty() {
                return Err("有一个 AI 命令没有填写名称".into());
            }
            if cmd_names.contains(&n) {
                return Err(format!("AI 命令名称「{n}」重复了"));
            }
            cmd_names.push(n);
        }

        let mut sn: Vec<&str> = Vec::new();
        let mut kws: Vec<&str> = Vec::new();
        for s in &self.snips {
            let n = s.name.trim();
            if n.is_empty() {
                return Err("有一个文本片段没有填写名称".into());
            }
            if sn.contains(&n) {
                return Err(format!("文本片段名称「{n}」重复了"));
            }
            sn.push(n);
            let k = s.keyword.trim();
            if !k.is_empty() {
                if k.chars().count() < 2 {
                    return Err(format!("片段「{n}」的关键词太短，至少 2 个字符"));
                }
                if kws.contains(&k) {
                    return Err(format!("片段关键词「{k}」重复了"));
                }
                kws.push(k);
            }
        }

        // 快捷链接
        let mut link_names: Vec<String> = Vec::new();
        let mut link_kws: Vec<String> = Vec::new();
        for l in &self.draft.quicklinks {
            let n = l.name.trim();
            if n.is_empty() {
                return Err("有一个快捷链接没有填写名称".into());
            }
            if l.link.trim().is_empty() {
                return Err(format!("快捷链接「{n}」没有填写链接"));
            }
            if link_names.iter().any(|x| x == n) {
                return Err(format!("快捷链接名称「{n}」重复了"));
            }
            link_names.push(n.to_string());
            let k = l.keyword.trim();
            if !k.is_empty() {
                if k.contains(char::is_whitespace) {
                    return Err(format!("快捷链接「{n}」的关键词不能包含空格"));
                }
                if custom::BUILTIN_PREFIXES.iter().any(|b| b.eq_ignore_ascii_case(k)) || web::find(k).is_some() {
                    return Err(format!("快捷链接关键词「{k}」和内置前缀冲突，换一个"));
                }
                if link_kws.iter().any(|x| x.eq_ignore_ascii_case(k)) {
                    return Err(format!("快捷链接关键词「{k}」重复了"));
                }
                link_kws.push(k.to_string());
            }
        }

        // 别名 / 置顶 / 快捷键：去掉空条目，检查重复
        self.draft.item_custom.retain(|c| !c.is_empty());
        let mut aliases: Vec<(String, String)> = Vec::new();
        for c in &self.draft.item_custom {
            let a = c.alias.trim().to_lowercase();
            if !a.is_empty() {
                if let Some((_, other)) = aliases.iter().find(|(x, _)| *x == a) {
                    return Err(format!("别名「{a}」同时用在了「{other}」和「{}」上", c.title));
                }
                aliases.push((a, c.title.clone()));
            }
            let h = c.hotkey.trim();
            if !h.is_empty() {
                let hk: HotKey = h
                    .parse()
                    .map_err(|_| format!("「{}」的快捷键「{h}」格式不对，例如 ctrl+alt+w", c.title))?;
                if let Some((_, other)) = seen.iter().find(|(x, _)| *x == hk) {
                    return Err(format!("「{}」的快捷键和{other}重复了", c.title));
                }
                if self.draft.window_hotkeys {
                    for info in window::LAYOUTS {
                        if let Some((code, key_label)) = info.key {
                            if HotKey::new(Some(HkModifiers::CONTROL | HkModifiers::ALT), code) == hk {
                                return Err(format!("「{}」的快捷键和窗口管理快捷键 Ctrl+Option+{key_label} 重复了", c.title));
                            }
                        }
                    }
                }
                seen.push((hk, format!("「{}」的快捷键", c.title)));
            }
        }
        self.sel_custom = self.sel_custom.min(self.draft.item_custom.len().saturating_sub(1));

        // 外观
        if !theme::is_system(&self.draft) && theme::find(&self.draft.theme).is_none() {
            self.draft.theme = "system".into();
        }
        let accent = self.draft.accent_color.trim().to_string();
        if !accent.is_empty() && theme::parse_hex(&accent).is_none() {
            return Err(format!("强调色「{accent}」格式不对，例如 #3B82F6"));
        }

        // 默认模型被删掉或改名时，改成第一个
        if !self.draft.ai_providers.is_empty() && !self.draft.ai_providers.iter().any(|p| p.name == self.draft.ai_default) {
            self.draft.ai_default = self.draft.ai_providers[0].name.clone();
        }
        Ok(())
    }

    // ───────────────────────── 绘制 ─────────────────────────

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        let mut outcome = Outcome::None;
        // 外观设置实时预览：设置窗口按草稿里的主题显示
        theme::sync(ctx, &self.draft);
        if theme::is_system(&self.draft) {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
        let t = theme::get();
        let sc = theme::scale();

        // 录制快捷键：截获下一次按键
        if let Some(field) = self.recording {
            let mut result: Option<Option<String>> = None;
            ctx.input_mut(|i| {
                for ev in &i.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                        if *key == Key::Escape && !modifiers.any() {
                            result = Some(None);
                            break;
                        }
                        if let Some(tok) = key_token(*key) {
                            let has_mod = modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.mac_cmd || modifiers.command;
                            let fkey = tok.len() > 1 && tok.starts_with('f') && tok[1..].chars().all(|c| c.is_ascii_digit());
                            if has_mod || fkey {
                                result = Some(Some(spec_from(modifiers, tok)));
                                break;
                            }
                        }
                    }
                }
                i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
            });
            match result {
                Some(Some(spec)) => {
                    let target = match field {
                        HotkeyField::Main => &mut self.draft.hotkey,
                        HotkeyField::Ai => &mut self.draft.ai_hotkey,
                        HotkeyField::Translate => &mut self.draft.translate_hotkey,
                        HotkeyField::Dictation => &mut self.draft.dictation_hotkey,
                        HotkeyField::Ocr => &mut self.draft.ocr_hotkey,
                        HotkeyField::OcrTranslate => &mut self.draft.ocr_translate_hotkey,
                        HotkeyField::Custom(i) => match self.draft.item_custom.get_mut(i) {
                            Some(c) => &mut c.hotkey,
                            None => &mut self.draft.dictation_hotkey,
                        },
                    };
                    *target = spec.clone();
                    self.recording = None;
                    self.set_message(format!("已设置为 {spec}，点「保存」后生效"), false);
                }
                Some(None) => self.recording = None,
                None => {}
            }
        } else {
            let (esc, save) = ctx.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::Escape),
                    i.consume_key(Modifiers::COMMAND, Key::S),
                )
            });
            if save {
                outcome = Outcome::Save;
            } else if esc {
                outcome = self.request_close();
            }
        }

        let frame = egui::Frame::none().fill(t.bg).rounding(14.0).stroke(Stroke::new(1.0_f32, t.border));

        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
            let w = ui.available_width();

            // 标题栏（可拖动窗口）
            let (hr, hresp) = ui.allocate_exact_size(Vec2::new(w, HEADER_H), Sense::click_and_drag());
            if hresp.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            let p = ui.painter();
            p.text(
                hr.left_center() + Vec2::new(22.0, 0.0),
                Align2::LEFT_CENTER,
                "RayCN 设置",
                FontId::proportional(17.0 * sc),
                t.text,
            );
            p.text(
                hr.right_center() - Vec2::new(22.0, 0.0),
                Align2::RIGHT_CENTER,
                "Cmd+S 保存 · Esc 关闭",
                FontId::proportional(12.5 * sc),
                t.text_faint,
            );
            p.line_segment([hr.left_bottom(), hr.right_bottom()], Stroke::new(1.0_f32, t.border));

            let body_h = (ui.available_height() - FOOTER_H).max(100.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);

                // 左侧导航（分组）
                ui.allocate_ui_with_layout(Vec2::new(NAV_W, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(Vec2::new(NAV_W, body_h));
                    ui.painter().rect_filled(ui.max_rect(), 0.0, t.surface);
                    // 每个滚动区要有自己的 id：左右两栏的父级 id 相同，不指定的话会共用同一个滚动位置
                    egui::ScrollArea::vertical()
                        .id_salt("settings-nav")
                        .auto_shrink([false, false])
                        .max_height(body_h)
                        .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                        ui.add_space(8.0);
                        let row_h = 32.0 * sc;
                        let hover_bg = theme::mix(t.surface, t.text, if t.dark { 0.06 } else { 0.05 });
                        for tab in Tab::ALL {
                            if let Some(g) = tab.group() {
                                ui.add_space(8.0);
                                let (gr, _) = ui.allocate_exact_size(Vec2::new(NAV_W, 22.0 * sc), Sense::hover());
                                ui.painter().text(
                                    gr.left_center() + Vec2::new(20.0, 0.0),
                                    Align2::LEFT_CENTER,
                                    g,
                                    FontId::proportional(12.0 * sc),
                                    t.text_faint,
                                );
                            }
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(NAV_W, row_h), Sense::click());
                            let r2 = r.shrink2(Vec2::new(10.0, 1.0));
                            let selected = self.tab == tab;
                            let p = ui.painter();
                            if selected {
                                p.rect_filled(r2, 7.0, t.selection);
                                let bar = egui::Rect::from_min_size(r2.min + Vec2::new(0.0, 7.0), Vec2::new(3.0, r2.height() - 14.0));
                                p.rect_filled(bar, 2.0, t.accent);
                            } else if resp.hovered() {
                                p.rect_filled(r2, 7.0, hover_bg);
                            }
                            p.text(
                                r2.left_center() + Vec2::new(14.0, 0.0),
                                Align2::LEFT_CENTER,
                                tab.label(),
                                FontId::proportional(14.5 * sc),
                                if selected { t.text } else { t.text_dim },
                            );
                            if resp.clicked() {
                                if self.tab != tab {
                                    self.scroll_top = true;
                                }
                                self.tab = tab;
                            }
                        }
                        ui.add_space(10.0);
                    });
                });

                let (sep, _) = ui.allocate_exact_size(Vec2::new(1.0, body_h), Sense::hover());
                ui.painter().rect_filled(sep, 0.0, t.border);

                // 右侧内容
                let cw = ui.available_width();
                ui.allocate_ui_with_layout(Vec2::new(cw, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                    let mut content = egui::ScrollArea::vertical()
                        .id_salt("settings-content")
                        .auto_shrink([false, false])
                        .max_height(body_h);
                    // 切换页面后回到顶部
                    if std::mem::take(&mut self.scroll_top) {
                        content = content.vertical_scroll_offset(0.0);
                    }
                    content
                        .show(ui, |ui| {
                            egui::Frame::none()
                                .inner_margin(egui::Margin { left: 34.0, right: 34.0, top: 20.0, bottom: 28.0 })
                                .show(ui, |ui| {
                                    ui.set_width(cw - 82.0);
                                    // 页面标题
                                    ui.label(RichText::new(self.tab.label()).size(22.0 * sc).strong().color(t.text));
                                    ui.label(RichText::new(self.tab.desc()).size(13.5 * sc).color(t.text_dim));
                                    ui.add_space(2.0);
                                    match self.tab {
                                        Tab::General => self.general_tab(ui),
                                        Tab::Appearance => self.appearance_tab(ui),
                                        Tab::Hotkeys => self.hotkeys_tab(ui),
                                        Tab::Quicklinks => self.links_tab(ui),
                                        Tab::Custom => self.custom_tab(ui),
                                        Tab::Ai => self.ai_tab(ui, ctx),
                                        Tab::Knowledge => self.knowledge_tab(ui),
                                        Tab::AiCommands => self.ai_commands_tab(ui),
                                        Tab::TranslateDictation => self.translate_tab(ui),
                                        Tab::Snippets => self.snippets_tab(ui),
                                        Tab::Scripts => self.scripts_tab(ui),
                                        Tab::Clipboard => self.clipboard_tab(ui),
                                        Tab::Files => self.files_tab(ui),
                                        Tab::Shell => self.shell_tab(ui),
                                        Tab::Advanced => self.advanced_tab(ui),
                                    }
                                    close_section(ui);
                                });
                        });
                });
            });

            // 底栏
            let (fr, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
            ui.painter().rect_filled(fr, 0.0, t.border);
            self.sync_text_fields();
            let dirty = self.is_dirty();
            ui.allocate_ui_with_layout(Vec2::new(w, FOOTER_H - 1.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(22.0);
                match &self.message {
                    Some((m, c)) => {
                        ui.label(RichText::new(m).size(13.5 * sc).color(*c));
                    }
                    None if dirty => {
                        ui.label(RichText::new("有未保存的修改").size(13.5 * sc).color(t.warning));
                    }
                    None => {
                        ui.label(RichText::new("修改后点「保存」，立即生效，不需要重启").size(13.5 * sc).color(t.text_faint));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(22.0);
                    let primary = egui::Button::new(RichText::new("保存并关闭").color(t.on_accent).strong())
                        .fill(t.accent)
                        .min_size(Vec2::new(96.0, 30.0));
                    if ui.add_enabled(dirty, primary).clicked() {
                        outcome = Outcome::SaveClose;
                    }
                    if ui.add_enabled(dirty, egui::Button::new("保存").min_size(Vec2::new(64.0, 30.0))).clicked() {
                        outcome = Outcome::Save;
                    }
                    if ui.add(egui::Button::new("关闭").min_size(Vec2::new(64.0, 30.0))).clicked() {
                        outcome = self.request_close();
                    }
                });
            });
        });

        outcome
    }

    fn request_close(&mut self) -> Outcome {
        if self.is_dirty() && !self.confirm_discard {
            self.confirm_discard = true;
            self.message = Some(("有未保存的修改：再按一次 Esc 或「关闭」放弃修改，Cmd+S 保存".into(), orange()));
            Outcome::None
        } else {
            Outcome::Close
        }
    }

    // ───────────────────────── 各个页面 ─────────────────────────

    fn appearance_tab(&mut self, ui: &mut egui::Ui) {
        let t = theme::get();
        let sc = theme::scale();

        section(ui, "主题");
        hint_text(ui, "点一下就能预览整个界面；点「保存」后生效，不保存直接关闭会恢复原来的主题");
        ui.add_space(6.0);
        let mut pick: Option<String> = None;
        let system = theme::is_system(&self.draft);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(14.0, 14.0);
            if theme_card(ui, None, "跟随系统", system, &self.draft) {
                pick = Some("system".into());
            }
            for th in theme::PRESETS {
                if theme_card(ui, Some(th), th.name, !system && self.draft.theme == th.id, &self.draft) {
                    pick = Some(th.id.to_string());
                }
            }
        });
        if let Some(id) = pick {
            self.draft.theme = id;
        }

        if theme::is_system(&self.draft) {
            section(ui, "跟随系统");
            hint_text(
                ui,
                &format!(
                    "按 macOS 的外观（系统设置 → 外观）自动切换。macOS 现在是{}外观",
                    if theme::system_dark() { "深色" } else { "浅色" }
                ),
            );
            egui::Grid::new("g_follow").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
                ui.label("浅色外观时");
                ui.horizontal_wrapped(|ui| {
                    for th in theme::PRESETS.iter().filter(|x| !x.dark) {
                        ui.selectable_value(&mut self.draft.theme_light, th.id.to_string(), th.name);
                    }
                });
                ui.end_row();
                ui.label("深色外观时");
                ui.horizontal_wrapped(|ui| {
                    for th in theme::PRESETS.iter().filter(|x| x.dark) {
                        ui.selectable_value(&mut self.draft.theme_dark, th.id.to_string(), th.name);
                    }
                });
                ui.end_row();
            });
        }

        section(ui, "强调色");
        hint_text(ui, "选中项、按钮、开关、链接的颜色；「主题默认」用每个主题自带的颜色");
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
            let is_default = self.draft.accent_color.trim().is_empty();
            if ui.selectable_label(is_default, "主题默认").clicked() {
                self.draft.accent_color.clear();
            }
            let current = theme::parse_hex(&self.draft.accent_color);
            for (name, v) in theme::ACCENTS {
                let c = theme::parse_hex(&format!("{v:06X}")).unwrap_or(t.accent);
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                let p = ui.painter();
                p.circle_filled(r.center(), 10.0, c);
                if current == Some(c) {
                    p.circle_stroke(r.center(), 13.0, Stroke::new(2.0_f32, t.text));
                } else if resp.hovered() {
                    p.circle_stroke(r.center(), 13.0, Stroke::new(1.0_f32, t.text_faint));
                }
                if resp.on_hover_text(*name).clicked() {
                    self.draft.accent_color = theme::to_hex(c);
                }
            }
            ui.add_space(8.0);
            ui.label("自定义");
            ui.add(egui::TextEdit::singleline(&mut self.draft.accent_color).desired_width(90.0).hint_text("#3B82F6"));
            let a = self.draft.accent_color.trim();
            if !a.is_empty() && theme::parse_hex(a).is_none() {
                ui.label(RichText::new("格式不对").color(red()));
            }
        });

        section(ui, "文字与窗口");
        egui::Grid::new("g_look").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("设置窗口字号");
            ui.horizontal(|ui| {
                for (name, v) in theme::FONT_SCALES {
                    ui.selectable_value(&mut self.draft.font_scale, *v, *name);
                }
            });
            ui.end_row();

            ui.label("搜索窗口不透明度");
            ui.add(
                egui::Slider::new(&mut self.draft.window_opacity, 0.8..=1.0)
                    .step_by(0.01)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
            );
            ui.end_row();
        });
        let _ = sc;
    }

    fn general_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "启动器");
        egui::Grid::new("g_general").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("唤起快捷键");
            hotkey_editor(ui, &mut self.draft.hotkey, HotkeyField::Main, &mut self.recording, false);
            ui.end_row();

            ui.label("点击别处时隐藏");
            ui.checkbox(&mut self.draft.hide_on_blur, "窗口失去焦点时自动隐藏");
            ui.end_row();

            ui.label("保留上次搜索");
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for (secs, name) in [
                        (0, "不保留"),
                        (60, "1 分钟"),
                        (300, "5 分钟"),
                        (900, "15 分钟"),
                        (3600, "1 小时"),
                        (crate::config::KEEP_FOREVER, "一直保留"),
                    ] {
                        ui.radio_value(&mut self.draft.keep_search_secs, secs, name);
                    }
                });
                hint_text(ui, "关闭窗口后这段时间内再打开，恢复上次输入的内容、结果和选中项；文字是全选的，直接输入就会替换，Esc 清空");
            });
            ui.end_row();

            ui.label("窗口宽度");
            ui.add(egui::Slider::new(&mut self.draft.width, 560.0..=1400.0).step_by(10.0).suffix(" 像素"));
            ui.end_row();

            ui.label("窗口高度");
            ui.add(egui::Slider::new(&mut self.draft.height, 320.0..=1000.0).step_by(10.0).suffix(" 像素"));
            ui.end_row();

            ui.label("最多显示结果");
            ui.add(egui::Slider::new(&mut self.draft.max_results, 10..=200).suffix(" 条"));
            ui.end_row();

            ui.label("首页使用方法");
            ui.checkbox(&mut self.draft.home_show_tips, "输入框为空时先显示使用方法（关掉后首页直接显示置顶和常用）");
            ui.end_row();

            ui.label("首页常用项");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.draft.home_recent, 0..=20).suffix(" 个"));
                hint_text(ui, "输入框为空时显示，0 = 不显示");
            });
            ui.end_row();

            ui.label("应用图标");
            ui.checkbox(&mut self.draft.show_icons, "在结果中显示应用图标");
            ui.end_row();

            ui.label("菜单栏图标");
            ui.checkbox(&mut self.draft.tray_icon, "在菜单栏显示放大镜图标");
            ui.end_row();
        });

        section(ui, "计算与换算");
        ui.horizontal_wrapped(|ui| {
            ui.label("默认货币");
            for (code, name) in [("CNY", "人民币"), ("USD", "美元"), ("HKD", "港币"), ("EUR", "欧元"), ("JPY", "日元"), ("GBP", "英镑")] {
                ui.selectable_value(&mut self.draft.currency_default, code.to_string(), name);
            }
            ui.add(egui::TextEdit::singleline(&mut self.draft.currency_default).desired_width(60.0));
        });
        hint_text(ui, "只写一种货币时（如 100 美元）换算成默认货币；汇率来自 open.er-api.com，每 12 小时更新，需要代理时用「AI 模型」页里的 HTTP 代理");

        section(ui, "默认搜索引擎");
        hint_text(ui, "普通搜索结果的末尾会显示这些搜索引擎，按勾选的顺序排列");
        ui.horizontal_wrapped(|ui| {
            for e in web::ENGINES {
                let mut on = self
                    .draft
                    .default_engines
                    .iter()
                    .any(|k| web::find(k).map(|x| x.key) == Some(e.key));
                if ui.checkbox(&mut on, format!("{}（{}）", e.name, e.key)).changed() {
                    if on {
                        self.draft.default_engines.push(e.key.to_string());
                    } else {
                        self.draft.default_engines.retain(|k| web::find(k).map(|x| x.key) != Some(e.key));
                    }
                }
            }
        });
        let order: Vec<&str> = self
            .draft
            .default_engines
            .iter()
            .filter_map(|k| web::find(k).map(|e| e.name))
            .collect();
        hint_text(ui, &format!("当前顺序：{}", if order.is_empty() { "（无）".to_string() } else { order.join(" → ") }));

        section(ui, "字体");
        let mut font = self.draft.font_path.clone().unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label("中文字体文件");
            ui.add(egui::TextEdit::singleline(&mut font).desired_width(380.0).hint_text("留空 = 自动使用苹方 / 冬青黑体"));
        });
        self.draft.font_path = if font.trim().is_empty() { None } else { Some(font.trim().to_string()) };
        hint_text(ui, "支持 .ttf / .ttc / .otf，例如 /Library/Fonts/思源黑体.otf");

        section(ui, "开机自启");
        match bundle_path() {
            Some(app) => {
                let name = app.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "RayCN".into());
                ui.horizontal(|ui| {
                    if ui.button("添加到登录项").clicked() {
                        add_login_item(&app);
                        self.set_message("已添加到登录项（第一次会请求「自动化」权限）", false);
                    }
                    if ui.button("从登录项移除").clicked() {
                        remove_login_item(&name);
                        self.set_message("已从登录项移除", false);
                    }
                });
                hint_text(ui, &format!("当前应用：{}", app.display()));
            }
            None => hint_text(ui, "现在是用 cargo run 运行的。用 bash scripts/bundle.sh 打包成 RayCN.app 并放到「应用程序」后，可以在这里设置开机自启"),
        }
    }

    fn hotkeys_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "全局快捷键");
        hint_text(ui, "点「录制」后直接按下组合键；可选的快捷键留空 = 不使用");
        egui::Grid::new("g_hotkeys").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("唤起 RayCN");
            hotkey_editor(ui, &mut self.draft.hotkey, HotkeyField::Main, &mut self.recording, false);
            ui.end_row();
            ui.label("AI 对话");
            hotkey_editor(ui, &mut self.draft.ai_hotkey, HotkeyField::Ai, &mut self.recording, true);
            ui.end_row();
            ui.label("翻译选中文本");
            hotkey_editor(ui, &mut self.draft.translate_hotkey, HotkeyField::Translate, &mut self.recording, true);
            ui.end_row();
            ui.label("听写");
            hotkey_editor(ui, &mut self.draft.dictation_hotkey, HotkeyField::Dictation, &mut self.recording, true);
            ui.end_row();
            ui.label("截图识别文字");
            hotkey_editor(ui, &mut self.draft.ocr_hotkey, HotkeyField::Ocr, &mut self.recording, true);
            ui.end_row();
            ui.label("截图翻译");
            hotkey_editor(ui, &mut self.draft.ocr_translate_hotkey, HotkeyField::OcrTranslate, &mut self.recording, true);
            ui.end_row();
        });
        hint_text(ui, "想用 Cmd+Space：先在「系统设置 → 键盘 → 键盘快捷键 → 聚焦」里关掉 Spotlight 的快捷键，再在这里手动输入 cmd+space");
        if ui.button("打开系统键盘快捷键设置").clicked() {
            platform::open_url("x-apple.systempreferences:com.apple.Keyboard-Settings.extension");
        }

        ui.horizontal(|ui| {
            hint_text(ui, "给某个应用、命令、快捷链接设置专属快捷键（例如 Ctrl+Option+W 打开微信）：");
            if ui.small_button("去「别名与置顶」设置").clicked() {
                self.tab = Tab::Custom;
                self.scroll_top = true;
            }
        });

        section(ui, "窗口管理");
        ui.checkbox(&mut self.draft.window_hotkeys, "启用 Ctrl+Option+方向键 等窗口管理快捷键");
        ui.add_enabled_ui(self.draft.window_hotkeys, |ui| {
            egui::Grid::new("g_win").num_columns(4).spacing([24.0, 6.0]).show(ui, |ui| {
                let mut col = 0;
                for info in window::LAYOUTS {
                    if let Some((_, key)) = info.key {
                        ui.label(RichText::new(format!("Ctrl+Option+{key}")).monospace());
                        ui.label(info.title);
                        col += 1;
                        if col % 2 == 0 {
                            ui.end_row();
                        }
                    }
                }
            });
        });
        hint_text(ui, "窗口管理需要「辅助功能」权限");
    }

    fn links_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "快捷链接");
        hint_text(ui, "常用网址、搜索模板、文件夹、应用深度链接都可以加。链接里写 {query}，使用时输入「关键词 空格 内容」，例如 tb 机械键盘");
        let mut list_op: Option<ListOp> = None;
        let mut try_open = false;

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_W);
                for (i, l) in self.draft.quicklinks.iter().enumerate() {
                    let mut text = if l.name.trim().is_empty() { "（未命名）".to_string() } else { l.name.clone() };
                    if !l.keyword.trim().is_empty() {
                        text = format!("{text}   {}", l.keyword.trim());
                    }
                    if ui.add_sized([LIST_W, 26.0], egui::SelectableLabel::new(self.sel_link == i, text)).clicked() {
                        self.sel_link = i;
                    }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button("＋ 添加", |ui| {
                        for preset in custom::presets() {
                            let label = if preset.keyword.is_empty() {
                                preset.name.clone()
                            } else {
                                format!("{}（{}）", preset.name, preset.keyword)
                            };
                            if ui.button(label).clicked() {
                                list_op = Some(ListOp::AddLink(preset));
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.button("删除").clicked() {
                        list_op = Some(ListOp::Delete);
                    }
                    if ui.button("↑").clicked() {
                        list_op = Some(ListOp::Up);
                    }
                    if ui.button("↓").clicked() {
                        list_op = Some(ListOp::Down);
                    }
                });
                if ui.button("恢复默认链接").clicked() {
                    list_op = Some(ListOp::ResetLinks);
                }
            });

            ui.separator();

            ui.vertical(|ui| {
                let Some(l) = self.draft.quicklinks.get_mut(self.sel_link) else {
                    hint_text(ui, "还没有快捷链接：点「＋ 添加」选择模板");
                    return;
                };
                egui::Grid::new("g_link").num_columns(2).spacing([20.0, 12.0]).min_col_width(70.0).show(ui, |ui| {
                    ui.label("名称");
                    ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(300.0));
                    ui.end_row();

                    ui.label("关键词");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut l.keyword).desired_width(110.0).hint_text("例如 tb"));
                        hint_text(ui, "输入「关键词 空格 内容」直接打开；可以不填");
                    });
                    ui.end_row();

                    ui.label("链接");
                    ui.add(
                        egui::TextEdit::singleline(&mut l.link)
                            .desired_width(440.0)
                            .hint_text("https://example.com/search?q={query} 或 ~/Documents/项目"),
                    );
                    ui.end_row();

                    ui.label("打开方式");
                    ui.vertical(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut l.open_with).desired_width(220.0).hint_text("留空 = 默认应用"));
                        ui.horizontal_wrapped(|ui| {
                            for app in ["Safari", "Google Chrome", "Arc", "Microsoft Edge", "Finder", "Visual Studio Code"] {
                                if ui.small_button(app).clicked() {
                                    l.open_with = app.to_string();
                                }
                            }
                        });
                    });
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("试一下").clicked() {
                        try_open = true;
                    }
                    let note = if l.needs_query() { "会用「RayCN」作为输入的内容打开" } else { "直接打开这个链接" };
                    hint_text(ui, note);
                });
                hint_text(ui, "占位符：{query} 输入的内容（网址里会自动编码）· {clipboard} 剪贴板文本 · {date} 今天日期 · {time} 当前时间");
                hint_text(ui, "也可以是文件夹（~/Documents/项目）、文件、应用深度链接（obsidian://、vscode://、weixin:// 等）");
            });
        });

        match list_op {
            Some(ListOp::AddLink(mut preset)) => {
                let base = preset.name.clone();
                let mut n = 2;
                while self.draft.quicklinks.iter().any(|l| l.name == preset.name) {
                    preset.name = format!("{base} {n}");
                    n += 1;
                }
                // 关键词重复时清空，让用户自己填
                if !preset.keyword.is_empty() && self.draft.quicklinks.iter().any(|l| l.keyword.eq_ignore_ascii_case(&preset.keyword)) {
                    preset.keyword.clear();
                }
                self.draft.quicklinks.push(preset);
                self.sel_link = self.draft.quicklinks.len() - 1;
            }
            Some(ListOp::ResetLinks) => {
                self.draft.quicklinks = custom::defaults();
                self.sel_link = 0;
            }
            Some(op) => list_move(&mut self.draft.quicklinks, &mut self.sel_link, op),
            None => {}
        }
        if try_open {
            if let Some(l) = self.draft.quicklinks.get(self.sel_link) {
                match l.open("RayCN") {
                    Ok(()) => self.set_message(format!("已打开：{}", l.target("RayCN")), false),
                    Err(e) => self.set_message(e, true),
                }
            }
        }
    }

    fn custom_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "别名、置顶与快捷键");
        hint_text(ui, "可以给应用、系统命令、快捷链接、文本片段、AI 命令、文件设置：");
        hint_text(ui, "· 别名：输入别名时这一项排第一（例如 wx → 微信）  · 置顶：显示在首页，搜索时更靠前  · 快捷键：全局快捷键，应用按一下打开、再按一下隐藏");
        hint_text(ui, "在 RayCN 里选中某一项：Cmd+Shift+P 置顶 / 取消置顶，Cmd+Shift+E 直接来这里设置");

        // 添加
        let mut add: Option<usize> = None;
        ui.horizontal(|ui| {
            ui.label("添加");
            ui.add(
                egui::TextEdit::singleline(&mut self.pick_query)
                    .desired_width(320.0)
                    .hint_text("搜索应用、命令、快捷链接、片段…例如 微信、锁屏"),
            );
        });
        let q = self.pick_query.trim().to_lowercase();
        if !q.is_empty() {
            let mut hits: Vec<(i64, usize)> = self
                .targets
                .iter()
                .enumerate()
                .filter_map(|(i, t)| self.matcher.score(&t.keys, &q).map(|s| (s, i)))
                .collect();
            hits.sort_by(|a, b| b.0.cmp(&a.0));
            if hits.is_empty() {
                hint_text(ui, "没有找到匹配的项目");
            }
            ui.horizontal_wrapped(|ui| {
                for (_, i) in hits.into_iter().take(10) {
                    let t = &self.targets[i];
                    if ui.button(format!("＋ {}（{}）", t.title, t.kind)).clicked() {
                        add = Some(i);
                    }
                }
            });
        }
        if let Some(i) = add {
            let (id, title) = (self.targets[i].id.clone(), self.targets[i].title.clone());
            self.sel_custom = match self.draft.item_custom.iter().position(|c| c.id == id) {
                Some(k) => k,
                None => {
                    self.draft.item_custom.push(ItemCustom {
                        id,
                        title,
                        ..Default::default()
                    });
                    self.draft.item_custom.len() - 1
                }
            };
            self.pick_query.clear();
        }

        section(ui, &format!("已设置（{} 项）", self.draft.item_custom.iter().filter(|c| !c.is_empty()).count()));
        let mut delete = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_W + 60.0);
                if self.draft.item_custom.is_empty() {
                    hint_text(ui, "还没有：在上面搜索并添加");
                }
                for (i, c) in self.draft.item_custom.iter().enumerate() {
                    let mut tags: Vec<String> = Vec::new();
                    if c.pinned {
                        tags.push("置顶".into());
                    }
                    if !c.alias.trim().is_empty() {
                        tags.push(c.alias.trim().to_string());
                    }
                    if !c.hotkey.trim().is_empty() {
                        tags.push(c.hotkey.trim().to_string());
                    }
                    let text = if tags.is_empty() { c.title.clone() } else { format!("{} · {}", c.title, tags.join(" · ")) };
                    if ui.add_sized([LIST_W + 60.0, 26.0], egui::SelectableLabel::new(self.sel_custom == i, text)).clicked() {
                        self.sel_custom = i;
                    }
                }
            });

            ui.separator();

            ui.vertical(|ui| {
                let sel = self.sel_custom;
                let recording = &mut self.recording;
                let targets = &self.targets;
                let Some(c) = self.draft.item_custom.get_mut(sel) else {
                    hint_text(ui, "在左边选择一项");
                    return;
                };
                ui.label(RichText::new(&c.title).size(15.0).strong());
                match targets.iter().find(|t| t.id == c.id) {
                    Some(t) => hint_text(ui, &format!("{} · {}", t.kind, t.subtitle)),
                    None if c.id.starts_with("file:") => hint_text(ui, c.id.trim_start_matches("file:")),
                    None => hint_text(ui, "现在找不到这个项目（应用可能已卸载，或者快捷链接 / 片段改了名字）"),
                };
                ui.add_space(6.0);
                egui::Grid::new("g_custom").num_columns(2).spacing([20.0, 12.0]).min_col_width(60.0).show(ui, |ui| {
                    ui.label("别名");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut c.alias).desired_width(140.0).hint_text("例如 wx、code"));
                        hint_text(ui, "输入别名时排第一");
                    });
                    ui.end_row();

                    ui.label("置顶");
                    ui.checkbox(&mut c.pinned, "显示在首页，搜索时更靠前");
                    ui.end_row();

                    ui.label("快捷键");
                    ui.vertical(|ui| {
                        hotkey_editor(ui, &mut c.hotkey, HotkeyField::Custom(sel), recording, true);
                        let note = if c.id.starts_with("app:") {
                            "按一下打开应用，应用已经在最前面时再按一下隐藏"
                        } else if c.id.starts_with("snip:") {
                            "按下后直接把片段插入到当前应用"
                        } else {
                            "按下后直接执行；需要输入内容或需要确认的，会打开 RayCN"
                        };
                        hint_text(ui, note);
                    });
                    ui.end_row();
                });
                ui.add_space(6.0);
                if ui.button("删除这一项").clicked() {
                    delete = true;
                }
            });
        });
        if delete && self.sel_custom < self.draft.item_custom.len() {
            self.draft.item_custom.remove(self.sel_custom);
            self.sel_custom = self.sel_custom.min(self.draft.item_custom.len().saturating_sub(1));
        }
    }

    fn ai_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section(ui, "大模型");
        hint_text(ui, "支持任何 OpenAI 兼容接口（/v1/chat/completions）。模型名称以服务商文档为准");

        let sel_name = self.draft.ai_providers.get(self.sel_provider).map(|p| p.name.clone());
        let test_line = sel_name.as_deref().and_then(|n| self.test_status(n));
        let mut test_clicked = false;
        let mut keychain_clicked = false;
        let mut make_default = false;
        let mut list_op: Option<ListOp> = None;

        ui.horizontal_top(|ui| {
            // 左：模型列表
            ui.vertical(|ui| {
                ui.set_width(LIST_W);
                for (i, p) in self.draft.ai_providers.iter().enumerate() {
                    let mut text = if p.name.trim().is_empty() { "（未命名）".to_string() } else { p.name.clone() };
                    if p.name == self.draft.ai_default {
                        text.push_str("  默认");
                    }
                    let warn = ai::check(p).is_err();
                    let rt = if warn { RichText::new(text).color(theme::get().text_dim) } else { RichText::new(text) };
                    if ui.add_sized([LIST_W, 26.0], egui::SelectableLabel::new(self.sel_provider == i, rt)).clicked() {
                        self.sel_provider = i;
                    }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button("＋ 添加", |ui| {
                        for preset in ai::presets() {
                            if ui.button(preset.name.as_str()).clicked() {
                                list_op = Some(ListOp::AddProvider(preset));
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.button("删除").clicked() {
                        list_op = Some(ListOp::Delete);
                    }
                    if ui.button("↑").clicked() {
                        list_op = Some(ListOp::Up);
                    }
                    if ui.button("↓").clicked() {
                        list_op = Some(ListOp::Down);
                    }
                });
                hint_text(ui, "灰色 = 还没配置完整");
            });

            ui.separator();

            // 右：详情
            ui.vertical(|ui| {
                let is_default = sel_name.as_deref() == Some(self.draft.ai_default.as_str());
                let show_key = &mut self.show_key;
                let Some(p) = self.draft.ai_providers.get_mut(self.sel_provider) else {
                    hint_text(ui, "还没有模型：点「＋ 添加」选择一个服务商");
                    return;
                };
                egui::Grid::new("g_provider").num_columns(2).spacing([20.0, 12.0]).min_col_width(80.0).show(ui, |ui| {
                    ui.label("名称");
                    ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(300.0));
                    ui.end_row();

                    ui.label("接口地址");
                    ui.add(egui::TextEdit::singleline(&mut p.base_url).desired_width(360.0).hint_text("https://api.example.com/v1"));
                    ui.end_row();

                    ui.label("API Key");
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut p.api_key)
                                    .password(!*show_key)
                                    .desired_width(260.0)
                                    .hint_text("sk-…（本地模型可以留空）"),
                            );
                            ui.checkbox(show_key, "显示");
                            let k = p.api_key.trim();
                            if !k.is_empty() && !k.starts_with("env:") && !k.starts_with("keychain:") && ui.button("存到钥匙串").clicked() {
                                keychain_clicked = true;
                            }
                        });
                        let k = p.api_key.trim();
                        if let Some(acc) = k.strip_prefix("keychain:") {
                            hint_text(ui, &format!("从「钥匙串」读取（服务 raycast-cn，账户 {}）", acc.trim()));
                        } else if let Some(var) = k.strip_prefix("env:") {
                            hint_text(ui, &format!("从环境变量 {} 读取", var.trim()));
                        } else if !k.is_empty() {
                            hint_text(ui, "建议点「存到钥匙串」，配置文件里就不会保存明文 Key");
                        }
                    });
                    ui.end_row();

                    ui.label("模型");
                    ui.add(egui::TextEdit::singleline(&mut p.model).desired_width(300.0).hint_text("例如 deepseek-chat"));
                    ui.end_row();

                    ui.label("温度");
                    ui.horizontal(|ui| {
                        let mut custom = p.temperature.is_some();
                        if ui.checkbox(&mut custom, "自定义").changed() {
                            p.temperature = if custom { Some(0.7) } else { None };
                        }
                        if let Some(t) = p.temperature.as_mut() {
                            ui.add(egui::Slider::new(t, 0.0..=2.0).step_by(0.1));
                        } else {
                            hint_text(ui, "使用服务商默认值");
                        }
                    });
                    ui.end_row();
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if is_default {
                        ui.label(RichText::new("默认模型").color(green()));
                    } else if ui.button("设为默认").clicked() {
                        make_default = true;
                    }
                    if ui.button("测试连接").clicked() {
                        test_clicked = true;
                    }
                    if let Some((line, color)) = &test_line {
                        ui.label(RichText::new(line).color(*color));
                    }
                });
                hint_text(ui, "测试会用当前填写的内容发一条很短的消息，不需要先保存");
            });
        });

        // 处理列表操作
        match list_op {
            Some(ListOp::AddProvider(mut preset)) => {
                let base = preset.name.clone();
                let mut n = 2;
                while self.draft.ai_providers.iter().any(|p| p.name == preset.name) {
                    preset.name = format!("{base} {n}");
                    n += 1;
                }
                self.draft.ai_providers.push(preset);
                self.sel_provider = self.draft.ai_providers.len() - 1;
            }
            Some(op) => list_move(&mut self.draft.ai_providers, &mut self.sel_provider, op),
            None => {}
        }
        if make_default {
            if let Some(p) = self.draft.ai_providers.get(self.sel_provider) {
                self.draft.ai_default = p.name.clone();
            }
        }
        if keychain_clicked {
            if let Some(p) = self.draft.ai_providers.get_mut(self.sel_provider) {
                let account = ai::keychain_account(&p.name);
                match ai::store_in_keychain(&account, p.api_key.trim()) {
                    Ok(()) => {
                        p.api_key = format!("keychain:{account}");
                        self.set_message("已存到钥匙串，配置文件里不再保存明文 Key（记得点「保存」）", false);
                    }
                    Err(e) => self.set_message(format!("存到钥匙串失败：{e}"), true),
                }
            }
        }
        if test_clicked {
            if let Some(p) = self.draft.ai_providers.get(self.sel_provider).cloned() {
                match ai::check(&p) {
                    Err(e) => self.set_message(e, true),
                    Ok(()) => {
                        self.test_name = p.name.clone();
                        let opts = AskOptions {
                            provider: p,
                            system: String::new(),
                            proxy: self.draft.ai_proxy.clone(),
                            timeout: std::time::Duration::from_secs(30),
                        };
                        self.tester.ask(opts, "test".into(), "请只回复两个字：成功".into(), true, 0, ctx);
                    }
                }
            }
        }

        section(ui, "对话设置");
        egui::Grid::new("g_chat").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("系统提示词");
            ui.add(egui::TextEdit::multiline(&mut self.draft.ai_system_prompt).desired_rows(3).desired_width(480.0));
            ui.end_row();

            ui.label("连续对话");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.draft.ai_history_turns, 0..=20).suffix(" 轮"));
                hint_text(ui, "追问时带上前几轮对话");
            });
            ui.end_row();

            ui.label("网络代理");
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.ai_proxy)
                        .desired_width(300.0)
                        .hint_text("留空 = 自动使用系统代理"),
                );
                hint_text(
                    ui,
                    &format!(
                        "AI、翻译、汇率都用这个。留空 = 自动使用系统代理（Clash 等「设置为系统代理」）；填 direct = 直连；也可以填 http://127.0.0.1:7890 或 socks5://127.0.0.1:7891。当前：{}",
                        crate::net::describe(&self.draft.ai_proxy)
                    ),
                );
            });
            ui.end_row();

            ui.label("超时");
            ui.add(egui::Slider::new(&mut self.draft.ai_timeout_secs, 10..=600).suffix(" 秒"));
            ui.end_row();
        });
    }

    fn test_status(&self, name: &str) -> Option<(String, Color32)> {
        if self.test_name != name {
            return None;
        }
        let t = self.tester.last()?;
        let secs = t.finished.unwrap_or_else(std::time::Instant::now).duration_since(t.started).as_secs_f32();
        let answer: String = t.answer.trim().chars().take(30).collect();
        Some(match &t.phase {
            AiPhase::Waiting | AiPhase::Streaming => ("正在连接…".to_string(), theme::get().text_dim),
            AiPhase::Done => (format!("连接成功（{secs:.1} 秒）：{answer}"), green()),
            AiPhase::Stopped => ("已停止".to_string(), theme::get().text_dim),
            AiPhase::Error(e) => (format!("失败：{e}"), red()),
        })
    }

    fn ai_commands_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "AI 命令");
        hint_text(ui, "先复制一段文字，再在 RayCN 里搜命令名称，就会用这里的提示词处理剪贴板内容");
        let provider_names: Vec<String> = self.draft.ai_providers.iter().map(|p| p.name.clone()).collect();
        let mut list_op: Option<ListOp> = None;

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_W);
                for (i, c) in self.draft.ai_commands.iter().enumerate() {
                    let text = if c.name.trim().is_empty() { "（未命名）".to_string() } else { c.name.clone() };
                    if ui.add_sized([LIST_W, 26.0], egui::SelectableLabel::new(self.sel_command == i, text)).clicked() {
                        self.sel_command = i;
                    }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("＋ 添加").clicked() {
                        list_op = Some(ListOp::AddCommand);
                    }
                    if ui.button("删除").clicked() {
                        list_op = Some(ListOp::Delete);
                    }
                    if ui.button("↑").clicked() {
                        list_op = Some(ListOp::Up);
                    }
                    if ui.button("↓").clicked() {
                        list_op = Some(ListOp::Down);
                    }
                });
                if ui.button("恢复默认命令").clicked() {
                    list_op = Some(ListOp::ResetCommands);
                }
            });

            ui.separator();

            ui.vertical(|ui| {
                let Some(c) = self.draft.ai_commands.get_mut(self.sel_command) else {
                    hint_text(ui, "还没有 AI 命令：点「＋ 添加」");
                    return;
                };
                egui::Grid::new("g_cmd").num_columns(2).spacing([20.0, 12.0]).min_col_width(80.0).show(ui, |ui| {
                    ui.label("名称");
                    ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(300.0));
                    ui.end_row();

                    ui.label("使用模型");
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut c.provider, String::new(), "当前选中的模型");
                        for n in &provider_names {
                            ui.radio_value(&mut c.provider, n.clone(), n.as_str());
                        }
                    });
                    ui.end_row();

                    ui.label("提示词");
                    ui.add(
                        egui::TextEdit::multiline(&mut c.prompt)
                            .desired_rows(10)
                            .desired_width(460.0)
                            .hint_text("例如：把下面的内容改写得更正式：\n\n{clipboard}"),
                    );
                    ui.end_row();
                });
                hint_text(ui, "占位符：{clipboard} 剪贴板文本、{date} 今天日期、{time} 当前时间（和文本片段一样）");
            });
        });

        match list_op {
            Some(ListOp::AddCommand) => {
                let mut n = 1;
                let mut name = "新命令".to_string();
                while self.draft.ai_commands.iter().any(|c| c.name == name) {
                    n += 1;
                    name = format!("新命令 {n}");
                }
                self.draft.ai_commands.push(AiCommand {
                    name,
                    prompt: "{clipboard}".into(),
                    provider: String::new(),
                });
                self.sel_command = self.draft.ai_commands.len() - 1;
            }
            Some(ListOp::ResetCommands) => {
                self.draft.ai_commands = ai::default_commands();
                self.sel_command = 0;
            }
            Some(op) => list_move(&mut self.draft.ai_commands, &mut self.sel_command, op),
            None => {}
        }
    }

    fn translate_tab(&mut self, ui: &mut egui::Ui) {
        let provider_names: Vec<String> = self.draft.ai_providers.iter().map(|p| p.name.clone()).collect();

        section(ui, "翻译（大模型）");
        egui::Grid::new("g_tr").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("翻译用的模型");
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.draft.translate_provider, String::new(), "跟随当前模型");
                for n in &provider_names {
                    ui.radio_value(&mut self.draft.translate_provider, n.clone(), n.as_str());
                }
            });
            ui.end_row();

            ui.label("外文译成");
            lang_picker(ui, &mut self.draft.translate_to_native);
            ui.end_row();

            ui.label("中文译成");
            lang_picker(ui, &mut self.draft.translate_to_foreign);
            ui.end_row();

            ui.label("自动翻译");
            ui.checkbox(&mut self.draft.translate_live, "停止输入后自动翻译（关掉 = 按回车才翻译）");
            ui.end_row();
        });
        hint_text(ui, "建议给翻译选一个便宜、快的模型；临时指定语言可以输入 fy ja 你好");

        section(ui, "截图识别文字（OCR）");
        egui::Grid::new("g_ocr").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("识别语言");
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for (code, name) in crate::ocr::LANGUAGES {
                        let mut on = self.draft.ocr_languages.iter().any(|l| l == code);
                        if ui.checkbox(&mut on, *name).changed() {
                            if on {
                                self.draft.ocr_languages.push(code.to_string());
                            } else {
                                self.draft.ocr_languages.retain(|l| l != code);
                            }
                        }
                    }
                });
                let order: Vec<&str> = self
                    .draft
                    .ocr_languages
                    .iter()
                    .filter_map(|c| crate::ocr::LANGUAGES.iter().find(|(k, _)| k == c).map(|(_, n)| *n))
                    .collect();
                hint_text(
                    ui,
                    &format!(
                        "按勾选的顺序优先：{}；日语、韩语和欧洲语言需要 macOS 13 以上，系统不支持时自动改用简体中文 + 英语",
                        if order.is_empty() { "（没选 = 系统默认，只识别英文）".to_string() } else { order.join(" → ") }
                    ),
                );
            });
            ui.end_row();

            ui.label("自动复制");
            ui.checkbox(&mut self.draft.ocr_copy, "识别完成后自动复制到剪贴板");
            ui.end_row();

            ui.label("屏幕录制权限");
            ui.horizontal(|ui| {
                let ok = crate::ocr::screen_capture_allowed();
                let (text, color) = if ok { ("已允许", green()) } else { ("未允许：截到的只有桌面背景", orange()) };
                ui.label(RichText::new(text).color(color));
                if ui.small_button("打开系统设置").clicked() {
                    platform::open_url(crate::ocr::SCREEN_CAPTURE_SETTINGS);
                }
            });
            ui.end_row();
        });
        hint_text(
            ui,
            "用法：搜「截图识别」「截图翻译」或按快捷键（默认 Ctrl+Option+O / Ctrl+Option+S），拖动框选区域，空格切换成选窗口，Esc 取消。\
             识别在本机完成、不联网；截图翻译用上面选的翻译模型。图片文件和剪贴板里的图片：Cmd+K →「识别图片里的文字」",
        );
        hint_text(ui, "授权屏幕录制后要重新打开 RayCN 才生效；用 cargo run 运行时，权限要给你用的终端");

        section(ui, "听写（macOS 本地语音识别）");
        egui::Grid::new("g_dt").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("听写语言");
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for (code, name) in [
                        ("zh-CN", "普通话"),
                        ("zh-HK", "粤语"),
                        ("zh-TW", "国语（台湾）"),
                        ("en-US", "英语"),
                        ("ja-JP", "日语"),
                        ("ko-KR", "韩语"),
                    ] {
                        ui.selectable_value(&mut self.draft.dictation_locale, code.to_string(), name);
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut self.draft.dictation_locale).desired_width(120.0).hint_text("zh-CN"));
            });
            ui.end_row();

            ui.label("仅本地识别");
            ui.checkbox(&mut self.draft.dictation_on_device_only, "语音不上传网络（需要在系统设置里下载听写语言）");
            ui.end_row();

            ui.label("停顿自动结束");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.draft.dictation_silence_secs, 0.0..=10.0).step_by(0.5).suffix(" 秒"));
                hint_text(ui, "0 = 只能按回车结束");
            });
            ui.end_row();

            ui.label("最长时长");
            ui.add(egui::Slider::new(&mut self.draft.dictation_max_secs, 10..=300).suffix(" 秒"));
            ui.end_row();

            ui.label("听写组件");
            match dictation::helper_path() {
                Some(p) => ui.label(RichText::new(format!("已就绪：{}", p.display())).color(green())),
                None => ui.label(RichText::new("没有找到：终端运行 xcode-select --install 后重新 cargo build").color(red())),
            };
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("麦克风权限").clicked() {
                platform::open_url(dictation::MIC_SETTINGS);
            }
            if ui.button("语音识别权限").clicked() {
                platform::open_url(dictation::SPEECH_SETTINGS);
            }
            if ui.button("系统听写设置（下载语言）").clicked() {
                platform::open_url("x-apple.systempreferences:com.apple.Keyboard-Settings.extension");
            }
        });
    }

    fn snippets_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "设置");
        ui.checkbox(&mut self.draft.snippet_auto_expand, "自动展开：在任意应用里输入关键词（如 ;mail）自动替换为片段内容");
        let (state, color) = match keytap::state() {
            keytap::STATE_RUNNING => ("自动展开正在运行", green()),
            keytap::STATE_NO_PERMISSION => ("缺少「输入监控」权限，授权后约 5 秒自动生效", orange()),
            _ => ("自动展开未运行（保存后启动）", theme::get().text_dim),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(state).color(color));
            if ui.small_button("输入监控权限").clicked() {
                platform::open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent");
            }
            if ui.small_button("辅助功能权限").clicked() {
                window::open_accessibility_settings();
            }
        });
        ui.checkbox(&mut self.draft.snippet_restore_clipboard, "插入后恢复原来的剪贴板文本");

        section(ui, &format!("片段（{} 个）", self.snips.len()));
        let mut list_op: Option<ListOp> = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_W);
                for (i, s) in self.snips.iter().enumerate() {
                    let mut text = if s.name.trim().is_empty() { "（未命名）".to_string() } else { s.name.clone() };
                    if !s.keyword.trim().is_empty() {
                        text = format!("{text}   {}", s.keyword.trim());
                    }
                    if ui.add_sized([LIST_W, 26.0], egui::SelectableLabel::new(self.sel_snippet == i, text)).clicked() {
                        self.sel_snippet = i;
                    }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("＋ 添加").clicked() {
                        list_op = Some(ListOp::AddSnippet);
                    }
                    if ui.button("删除").clicked() {
                        list_op = Some(ListOp::Delete);
                    }
                    if ui.button("↑").clicked() {
                        list_op = Some(ListOp::Up);
                    }
                    if ui.button("↓").clicked() {
                        list_op = Some(ListOp::Down);
                    }
                });
            });

            ui.separator();

            ui.vertical(|ui| {
                let Some(s) = self.snips.get_mut(self.sel_snippet) else {
                    hint_text(ui, "还没有片段：点「＋ 添加」");
                    return;
                };
                egui::Grid::new("g_snip").num_columns(2).spacing([20.0, 12.0]).min_col_width(60.0).show(ui, |ui| {
                    ui.label("名称");
                    ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(300.0));
                    ui.end_row();

                    ui.label("关键词");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut s.keyword).desired_width(140.0).hint_text(";mail"));
                        hint_text(ui, "可以不填；建议以 ; 开头");
                    });
                    ui.end_row();

                    ui.label("内容");
                    ui.add(
                        egui::TextEdit::multiline(&mut s.text)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(12)
                            .desired_width(480.0),
                    );
                    ui.end_row();
                });
            });
        });
        hint_text(
            ui,
            "占位符：{date} {time} {datetime} {weekday} {date+3} {date-7} {date:%Y年%m月%d日} {clipboard} {uuid} {cursor}（插入后光标停在这里）",
        );

        match list_op {
            Some(ListOp::AddSnippet) => {
                let mut n = 1;
                let mut name = "新片段".to_string();
                while self.snips.iter().any(|s| s.name == name) {
                    n += 1;
                    name = format!("新片段 {n}");
                }
                self.snips.push(SnipDraft {
                    name,
                    keyword: String::new(),
                    text: String::new(),
                });
                self.sel_snippet = self.snips.len() - 1;
            }
            Some(op) => list_move(&mut self.snips, &mut self.sel_snippet, op),
            None => {}
        }
    }

    fn scripts_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "脚本命令");
        hint_text(ui, "兼容 Raycast Script Commands：把脚本放进脚本文件夹，脚本开头用注释写 @raycast.title、@raycast.mode 等，就会变成可以搜索的命令。");
        hint_text(ui, "bash、zsh、Python、Node、Ruby、Swift、AppleScript 都可以；Raycast 社区仓库里有几百个现成的脚本可以直接用。");
        ui.horizontal_wrapped(|ui| {
            if ui.button("打开脚本文件夹").clicked() {
                if let Some(d) = scripts::resolve_dirs(&self.draft.script_dirs).into_iter().next() {
                    let _ = std::fs::create_dir_all(&d);
                    platform::open_path(&d);
                }
            }
            if ui.button("重新加载").clicked() {
                self.requests.push(Request::ReloadScripts);
                self.set_message("已重新加载脚本", false);
            }
            if ui.button("Raycast 社区脚本").clicked() {
                platform::open_url("https://github.com/raycast/script-commands/tree/master/commands");
            }
            if ui.button("元数据写法").clicked() {
                platform::open_url("https://github.com/raycast/script-commands#metadata");
            }
        });

        egui::Grid::new("g_scripts").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("脚本目录");
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.scripts_text)
                        .desired_rows(3)
                        .desired_width(420.0)
                        .hint_text("每行一个，例如：\n~/Documents/script-commands"),
                );
                hint_text(ui, &format!("留空 = 默认目录 {}（第一次运行时放了 4 个示例脚本）", scripts::default_dir().display()));
                hint_text(ui, "会搜索子文件夹（最多 3 层）；文件名带 .template. 的需要先修改里面的配置再去掉 .template.");
            });
            ui.end_row();
        });

        section(ui, "新建脚本");
        ui.horizontal_wrapped(|ui| {
            ui.label("名称");
            ui.add(egui::TextEdit::singleline(&mut self.new_script_title).desired_width(200.0).hint_text("例如 打开今天的笔记"));
            for m in scripts::Mode::ALL {
                ui.radio_value(&mut self.new_script_mode, m.key().to_string(), m.label());
            }
            if ui.button("新建并打开").clicked() {
                let title = if self.new_script_title.trim().is_empty() { "新脚本".to_string() } else { self.new_script_title.trim().to_string() };
                self.requests.push(Request::NewScript(title, self.new_script_mode.clone()));
                self.new_script_title.clear();
            }
        });
        hint_text(ui, "显示输出 = 在 RayCN 里显示全部输出 · 显示最后一行 = 底栏显示最后一行 · 静默 = 关闭窗口，用通知显示最后一行 · 内联 = 结果直接显示在列表里，按 refreshTime 自动刷新");
        hint_text(ui, "脚本在新目录里的话，先把目录加到上面并保存；有参数的脚本回车后逐个输入（Tab 下一个），needsConfirmation 的要连按两次回车");

        section(ui, &format!("已加载（{} 个）", self.script_list.len()));
        if self.script_list.is_empty() {
            hint_text(ui, "还没有脚本：点「新建并打开」，或者把脚本放进脚本文件夹后点「重新加载」");
        }
        egui::Grid::new("g_script_list").num_columns(3).spacing([16.0, 4.0]).striped(true).show(ui, |ui| {
            for (title, mode, path) in self.script_list.iter().take(300) {
                ui.label(title);
                ui.label(RichText::new(mode).color(theme::get().text_dim));
                ui.label(RichText::new(path).size(11.5).color(theme::get().text_faint));
                ui.end_row();
            }
        });
        if !self.script_warnings.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("有 {} 个脚本没有加载：", self.script_warnings.len())).color(orange()));
            for w in self.script_warnings.iter().take(50) {
                hint_text(ui, w);
            }
        }
    }

    fn clipboard_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "剪贴板历史");
        egui::Grid::new("g_clip").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("记录历史");
            ui.checkbox(&mut self.draft.clipboard_history, "记录复制过的文本（输入 cb 查看）");
            ui.end_row();

            ui.label("最多保存");
            ui.add(egui::Slider::new(&mut self.draft.clipboard_max, 20..=2000).suffix(" 条"));
            ui.end_row();

            ui.label("回车操作");
            ui.checkbox(&mut self.draft.clipboard_paste, "回车直接粘贴到前一个应用（关掉 = 只复制）");
            ui.end_row();

            ui.label("记录图片");
            ui.checkbox(&mut self.draft.clipboard_images, "截图、复制的图片（保存为 PNG，会占用磁盘空间）");
            ui.end_row();

            ui.label("记录文件");
            ui.checkbox(&mut self.draft.clipboard_files, "在访达中复制的文件和文件夹（只记录路径，不复制文件本身）");
            ui.end_row();
        });
        hint_text(ui, "密码管理器标记为「隐藏 / 临时」的内容不会被记录；历史明文保存在本机；输入 cb 图片 / cb 文件 只看某一类");
        if ui.button("打开图片保存位置").clicked() {
            platform::open_path(&crate::clipboard::images_dir());
        }
        if ui.button("清空剪贴板历史").clicked() {
            self.requests.push(Request::ClearClipboard);
            self.set_message("剪贴板历史已清空", false);
        }
    }

    fn knowledge_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "知识库目录");
        egui::Grid::new("g_kb_paths").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("检索的目录");
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.kb_paths_text)
                        .desired_rows(3)
                        .desired_width(420.0)
                        .hint_text("每行一个，支持 ~/，例如：\n~/know/知识库"),
                );
                hint_text(ui, "读取目录里所有 Markdown 文件（.md），包括子目录；隐藏目录（.obsidian 等）会跳过");
            });
            ui.end_row();

            let vaults: Vec<std::path::PathBuf> = crate::kb::obsidian_vaults();
            if !vaults.is_empty() {
                ui.label("本机的 Obsidian 库");
                ui.vertical(|ui| {
                    let current = crate::kb::resolve_roots(&lines_of(&self.kb_paths_text));
                    for v in vaults.iter().take(8) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(home_short(v)).monospace());
                            if current.iter().any(|c| c == v) {
                                ui.label(RichText::new("已添加").color(theme::get().text_dim));
                            } else if ui.small_button("添加").clicked() {
                                if !self.kb_paths_text.trim().is_empty() && !self.kb_paths_text.ends_with('\n') {
                                    self.kb_paths_text.push('\n');
                                }
                                self.kb_paths_text.push_str(&home_short(v));
                                self.kb_tester.invalidate();
                            }
                        });
                    }
                });
                ui.end_row();
            }

            ui.label("排除");
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.kb_exclude_text)
                        .desired_rows(3)
                        .desired_width(420.0)
                        .hint_text("每行一个：目录名（如 10-个人生活）或路径（如 ~/know/知识库/99-附件资源）"),
                );
                hint_text(ui, "不想发给大模型的内容（个人、账号密码等）放在这里排除");
            });
            ui.end_row();
        });
        {
            let draft = crate::kb::KbSettings {
                roots: crate::kb::resolve_roots(&lines_of(&self.kb_paths_text)),
                exclude: lines_of(&self.kb_exclude_text),
                top_k: 1,
                max_chars: 1000,
                per_file: 1,
            };
            let lines = crate::kb::network_status(&draft);
            if !lines.is_empty() {
                for line in &lines {
                    ui.label(RichText::new(format!("• {line}")).size(13.0 * theme::scale()).color(theme::get().text_dim));
                }
                hint_text(ui, "网络盘上的知识库会按修改时间同步到本机缓存（只复制改过的文件，每 5 分钟检查一次），检索读本机缓存；断开时照样能用");
            }
        }

        section(ui, "引用方式");
        egui::Grid::new("g_kb_use").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("AI 对话");
            ui.checkbox(&mut self.draft.kb_in_ai, "「ai 问题」也默认引用知识库（关掉后只有「kb 问题」引用）");
            ui.end_row();

            ui.label("最多引用");
            ui.add(egui::Slider::new(&mut self.draft.kb_top_k, 1..=15).suffix(" 段"));
            ui.end_row();

            ui.label("资料总长度");
            ui.vertical(|ui| {
                ui.add(egui::Slider::new(&mut self.draft.kb_max_chars, 2000..=30000).step_by(1000.0).suffix(" 字"));
                hint_text(ui, "越长回答越全面，但更慢、更费 token；本地小模型建议 4000 字以内");
            });
            ui.end_row();
        });

        section(ui, "测试检索");
        let draft = {
            let mut c = self.draft.clone();
            c.kb_paths = lines_of(&self.kb_paths_text);
            c.kb_exclude = lines_of(&self.kb_exclude_text);
            crate::kb::KbSettings::from_config(&c)
        };
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.kb_test_query)
                    .desired_width(420.0)
                    .hint_text("输入问题或关键词，看看会引用哪些资料"),
            );
        });
        let q = self.kb_test_query.trim().to_string();
        if !q.is_empty() {
            if !draft.is_configured() {
                hint_text(ui, "先在上面填写知识库目录");
            } else {
                let ctx = ui.ctx().clone();
                self.kb_tester.search(&draft, &q, &ctx);
                match self.kb_tester.result_for(&draft, &q) {
                    None => hint_text(ui, "正在检索…"),
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(orange()));
                    }
                    Some(Ok(r)) => {
                        hint_text(
                            ui,
                            &format!(
                                "检索 {} 个 Markdown 文件 · {} 个包含关键词 · 用时 {:.2} 秒 · 关键词：{}",
                                r.files_total,
                                r.files_hit,
                                r.elapsed.as_secs_f32(),
                                r.terms.join(" ")
                            ),
                        );
                        if let Some(n) = &r.note {
                            ui.label(RichText::new(n).color(orange()));
                        }
                        if r.sources.is_empty() {
                            ui.label("没有找到相关内容");
                        }
                        let total: usize = r.sources.iter().map(|s| s.text.chars().count()).sum();
                        for (i, src) in r.sources.iter().enumerate() {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("[{}] {}", i + 1, src.label())).strong());
                                ui.label(RichText::new(format!("{} · 得分 {:.1} · {} 字", src.rel, src.score, src.text.chars().count())).color(theme::get().text_dim));
                            });
                            let preview: String = src.text.chars().take(160).collect::<String>().replace('\n', " ");
                            ui.label(RichText::new(preview).size(12.5).color(theme::get().text_dim));
                        }
                        if !r.sources.is_empty() {
                            hint_text(ui, &format!("一共 {total} 字会发给大模型"));
                        }
                    }
                }
            }
        }

        section(ui, "用法");
        hint_text(ui, "kb 问题：先检索知识库，再让 AI 根据资料回答，回答里用 [1] [2] 标注来源，资料列在回答下面，回车用 Obsidian 打开原文");
        hint_text(ui, "kbs 关键词：只搜索知识库，列出相关段落，不调用 AI");
        hint_text(ui, "检索在本机完成，不需要建索引；只有被引用的几段资料会和问题一起发给你选择的大模型。用本地模型（Ollama）可以完全离线");
    }

    fn files_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "文件索引");
        ui.checkbox(&mut self.draft.file_index, "自建文件索引：毫秒级按文件名搜索，支持拼音，实时跟随文件变化（推荐）");
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&self.index_status).color(theme::get().text_dim));
            if self.draft.file_index && ui.small_button("立即重建索引").clicked() {
                self.requests.push(Request::RebuildIndex);
                self.set_message("正在后台重建文件索引…", false);
            }
        });
        hint_text(ui, "关掉后只用 Spotlight 搜索。索引会跳过隐藏文件、~/Library、node_modules、target 等目录；iCloud 云盘会单独加入");
        egui::Grid::new("g_index").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("索引的目录");
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.roots_text)
                        .desired_rows(3)
                        .desired_width(400.0)
                        .hint_text("每行一个，支持 ~/，例如：\n~\n/Volumes/移动硬盘"),
                );
                hint_text(ui, "留空 = 个人文件夹");
            });
            ui.end_row();

            ui.label("排除");
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.exclude_text)
                        .desired_rows(3)
                        .desired_width(400.0)
                        .hint_text("每行一个：目录名（如 dist）或路径（如 ~/Movies）"),
                );
                hint_text(ui, "目录名 = 所有同名目录都不索引；路径 = 只排除这一个");
            });
            ui.end_row();
        });

        section(ui, "网络盘和其他磁盘");
        ui.add_enabled_ui(self.draft.file_index, |ui| {
            egui::Grid::new("g_net").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
                ui.label("自动加入网络盘");
                ui.vertical(|ui| {
                    ui.checkbox(&mut self.draft.file_auto_network, "/Volumes 下的 SMB、NFS、AFP、WebDAV 网络盘挂上后自动加入索引");
                    hint_text(ui, "断开后先隐藏它的结果（缓存保留），重新挂上马上能搜到，然后在后台重新扫描");
                });
                ui.end_row();

                ui.label("定时重新扫描");
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (mins, name) in [(0u64, "不定时"), (10, "10 分钟"), (30, "30 分钟"), (60, "1 小时"), (180, "3 小时")] {
                            ui.radio_value(&mut self.draft.file_network_rescan_mins, mins, name);
                        }
                    });
                    hint_text(ui, "网络盘上别人或别的电脑改的文件不会实时通知本机，靠定时扫描补上；不定时 = 只在挂上时扫描一次");
                });
                ui.end_row();

                ui.label("进入挂载点");
                ui.vertical(|ui| {
                    ui.checkbox(&mut self.draft.file_cross_mounts, "索引目录里挂载的其他磁盘也一起索引（例如挂在个人文件夹里的 ~/Kiri）");
                    hint_text(ui, "默认不进入：这类挂载可能很大、很慢；想单独索引某一个，把它加到上面「索引的目录」里");
                });
                ui.end_row();
            });
            if !self.index_network.is_empty() {
                ui.add_space(6.0);
                for line in &self.index_network {
                    ui.label(RichText::new(format!("• {line}")).size(13.0 * theme::scale()).color(theme::get().text_dim));
                }
            }
        });
        hint_text(ui, "每个网络盘单独扫描，断线卡住也不影响本机文件的搜索；fc 全文搜索依赖 Spotlight，对网络盘无效");

        section(ui, "搜索");
        egui::Grid::new("g_files").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("主搜索显示文件");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.draft.file_in_main_search, "不用输入 f，直接搜索时也显示匹配的文件");
                ui.add_enabled(
                    self.draft.file_in_main_search,
                    egui::Slider::new(&mut self.draft.file_main_max, 1..=20).suffix(" 个"),
                );
            });
            ui.end_row();

            ui.label("默认排序");
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.draft.file_sort, "modified".to_string(), "修改时间（新的在前）");
                ui.radio_value(&mut self.draft.file_sort, "relevance".to_string(), "名称相关度");
            });
            ui.end_row();

            ui.label("最多显示");
            ui.add(egui::Slider::new(&mut self.draft.file_max_results, 20..=1000).suffix(" 个"));
            ui.end_row();

            ui.label("缩略图");
            ui.checkbox(&mut self.draft.file_thumbnails, "显示文件缩略图（PDF 第一页、图片、视频画面等）");
            ui.end_row();

            ui.label("补充扫描");
            ui.checkbox(&mut self.draft.file_fallback_scan, "索引还没建好时，直接扫描磁盘找 Spotlight 漏掉的文件（最多 2.5 秒）");
            ui.end_row();
        });
        hint_text(ui, "用法：f 简历 · f jl（拼音首字母）· f 报告 .pdf · f #图片（最近的图片）· f 项目 方案（文件夹 + 文件名）· fc 内容（全文搜索）");
        hint_text(ui, "结果里：Cmd+Y 快速预览 · Cmd+回车 在访达中显示 · Shift+Cmd+C 复制路径 · Tab 切换排序");
    }

    fn shell_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "运行命令（> 命令）");
        egui::Grid::new("g_shell").num_columns(2).spacing([28.0, 14.0]).min_col_width(150.0).show(ui, |ui| {
            ui.label("Shell");
            ui.add(egui::TextEdit::singleline(&mut self.draft.shell).desired_width(260.0).hint_text("留空 = $SHELL（默认 /bin/zsh）"));
            ui.end_row();

            ui.label("Shell 参数");
            ui.vertical(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.args_text).desired_width(260.0).hint_text("-l -c"));
                hint_text(ui, "PATH 写在 ~/.zshrc 里（如 nvm）时改成 -l -i -c");
            });
            ui.end_row();

            ui.label("超时");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.draft.shell_timeout_secs, 0..=3600).suffix(" 秒"));
                hint_text(ui, "0 = 不限制");
            });
            ui.end_row();

            ui.label("Cmd+回车 用的终端");
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.draft.terminal, "Terminal".to_string(), "系统终端");
                ui.radio_value(&mut self.draft.terminal, "iTerm".to_string(), "iTerm");
            });
            ui.end_row();
        });
    }

    fn advanced_tab(&mut self, ui: &mut egui::Ui) {
        section(ui, "文件位置");
        egui::Grid::new("g_paths").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
            ui.label("配置文件");
            ui.label(RichText::new(config_path().display().to_string()).monospace());
            ui.end_row();
            ui.label("数据文件夹");
            ui.label(RichText::new(data_dir().display().to_string()).monospace());
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("打开配置文件（JSON）").clicked() {
                platform::exec("open", &["-t".to_string(), config_path().display().to_string()]);
            }
            if ui.button("打开数据文件夹").clicked() {
                platform::open_path(&data_dir());
            }
            if ui.button("重新扫描应用").clicked() {
                self.requests.push(Request::Rescan);
                self.set_message("正在重新扫描应用…", false);
            }
        });
        hint_text(ui, "直接改 JSON 文件后需要重启 RayCN；在这里修改则立即生效");

        section(ui, "系统权限");
        ui.horizontal_wrapped(|ui| {
            for (name, url) in [
                ("辅助功能", "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"),
                ("输入监控", "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"),
                ("麦克风", dictation::MIC_SETTINGS),
                ("语音识别", dictation::SPEECH_SETTINGS),
                ("自动化", "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation"),
                ("屏幕录制", crate::ocr::SCREEN_CAPTURE_SETTINGS),
            ] {
                if ui.button(name).clicked() {
                    platform::open_url(url);
                }
            }
        });
        hint_text(ui, "用 cargo run 运行时，这些权限要授予你用的终端；打包成 RayCN.app 后授予 RayCN");

        section(ui, "恢复默认");
        let label = if self.confirm_reset { "确认：恢复所有默认设置" } else { "恢复默认设置…" };
        if ui.button(RichText::new(label).color(if self.confirm_reset { orange() } else { theme::get().text })).clicked() {
            if self.confirm_reset {
                self.draft = Config::default();
                self.roots_text = self.draft.file_roots.join("\n");
                self.exclude_text = self.draft.file_exclude.join("\n");
                self.kb_paths_text = self.draft.kb_paths.join("\n");
                self.kb_exclude_text = self.draft.kb_exclude.join("\n");
                self.scripts_text = self.draft.script_dirs.join("\n");
                self.args_text = self.draft.shell_args.join(" ");
                self.sel_provider = 0;
                self.sel_command = 0;
                self.confirm_reset = false;
                self.set_message("已恢复默认设置（文本片段不变），点「保存」生效；注意 AI 模型的 API Key 也会被清空", false);
            } else {
                self.confirm_reset = true;
            }
        }
    }
}

// ───────────────────────── 小工具 ─────────────────────────

enum ListOp {
    AddProvider(AiProvider),
    AddLink(Quicklink),
    ResetLinks,
    AddCommand,
    AddSnippet,
    ResetCommands,
    Delete,
    Up,
    Down,
}

fn list_move<T>(list: &mut Vec<T>, sel: &mut usize, op: ListOp) {
    if list.is_empty() {
        return;
    }
    let i = (*sel).min(list.len() - 1);
    match op {
        ListOp::Delete => {
            list.remove(i);
            *sel = i.min(list.len().saturating_sub(1));
        }
        ListOp::Up if i > 0 => {
            list.swap(i, i - 1);
            *sel = i - 1;
        }
        ListOp::Down if i + 1 < list.len() => {
            list.swap(i, i + 1);
            *sel = i + 1;
        }
        _ => {}
    }
}

/// 主题预览卡片，返回是否被点击。`preview` = None 表示「跟随系统」
fn theme_card(ui: &mut egui::Ui, preview: Option<&theme::Theme>, name: &str, selected: bool, cfg: &Config) -> bool {
    let t = theme::get();
    let sc = theme::scale();
    let size = Vec2::new(150.0, 88.0 + 30.0 * sc);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let pr = egui::Rect::from_min_size(rect.min, Vec2::new(size.x, 88.0));
    match preview {
        Some(th) => draw_theme_preview(p, pr, th),
        None => {
            // 跟随系统：左边浅色主题、右边深色主题
            let light = theme::find(&cfg.theme_light).unwrap_or(&theme::PRESETS[1]);
            let dark = theme::find(&cfg.theme_dark).unwrap_or(&theme::PRESETS[0]);
            let mid = pr.center().x;
            let left = egui::Rect::from_min_max(pr.min, egui::pos2(mid, pr.max.y));
            let right = egui::Rect::from_min_max(egui::pos2(mid, pr.min.y), pr.max);
            draw_theme_preview(&p.with_clip_rect(left), pr, light);
            draw_theme_preview(&p.with_clip_rect(right), pr, dark);
        }
    }
    let stroke = if selected {
        Stroke::new(2.5_f32, t.accent)
    } else if resp.hovered() {
        Stroke::new(1.5_f32, t.text_faint)
    } else {
        Stroke::new(1.0_f32, t.border)
    };
    p.rect_stroke(pr, 10.0, stroke);
    let label = name.to_string();
    p.text(
        egui::pos2(rect.center().x, pr.bottom() + 15.0 * sc),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0 * sc),
        if selected { t.text } else { t.text_dim },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// 画一个迷你的启动器界面：搜索框 + 三行结果（第一行选中）
fn draw_theme_preview(p: &egui::Painter, r: egui::Rect, th: &theme::Theme) {
    p.rect_filled(r, 10.0, th.bg);
    let inner = r.shrink(10.0);
    let search = egui::Rect::from_min_size(inner.min, Vec2::new(inner.width(), 13.0));
    p.rect_filled(search, 4.0, th.surface);
    p.rect_filled(
        egui::Rect::from_min_size(search.min + Vec2::new(6.0, 5.0), Vec2::new(inner.width() * 0.4, 3.0)),
        1.5,
        th.text_faint,
    );
    for k in 0..3 {
        let y = inner.min.y + 20.0 + k as f32 * 17.0;
        let row = egui::Rect::from_min_size(egui::pos2(inner.min.x, y), Vec2::new(inner.width(), 15.0));
        if k == 0 {
            p.rect_filled(row, 4.0, th.selection);
        }
        let badge = egui::Rect::from_min_size(row.min + Vec2::new(4.0, 3.0), Vec2::splat(9.0));
        p.rect_filled(badge, 2.5, if k == 0 { th.accent } else { th.text_faint });
        let line_w = inner.width() * [0.55, 0.42, 0.48][k];
        p.rect_filled(
            egui::Rect::from_min_size(row.min + Vec2::new(18.0, 4.0), Vec2::new(line_w, 3.0)),
            1.5,
            if k == 0 { th.text } else { th.text_dim },
        );
        p.rect_filled(
            egui::Rect::from_min_size(row.min + Vec2::new(18.0, 9.0), Vec2::new(line_w * 0.6, 2.0)),
            1.0,
            th.text_faint,
        );
    }
}

thread_local! {
    /// 正在画的卡片：(背景占位, 卡片顶部)
    static CARD: RefCell<Option<(egui::layers::ShapeIdx, f32)>> = const { RefCell::new(None) };
}

/// 开始一个新的卡片（自动结束上一个）。卡片背景在内容画完后补上
/// 多行文本 → 每行一项（去掉空行）
fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

/// /Users/xxx/know → ~/know
fn home_short(p: &std::path::Path) -> String {
    if let Some(h) = dirs::home_dir() {
        if let Ok(rest) = p.strip_prefix(&h) {
            return format!("~/{}", rest.display());
        }
    }
    p.display().to_string()
}

fn section(ui: &mut egui::Ui, title: &str) {
    close_section(ui);
    let t = theme::get();
    ui.add_space(16.0);
    let bg = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().min.y;
    ui.add_space(14.0);
    ui.label(RichText::new(title).size(16.0 * theme::scale()).strong().color(t.text));
    ui.add_space(4.0);
    CARD.with(|c| *c.borrow_mut() = Some((bg, top)));
}

/// 结束当前卡片：在内容后面画圆角背景
fn close_section(ui: &mut egui::Ui) {
    let Some((idx, top)) = CARD.with(|c| c.borrow_mut().take()) else { return };
    ui.add_space(14.0);
    let t = theme::get();
    let r = ui.max_rect();
    let rect = egui::Rect::from_min_max(egui::pos2(r.left() - 18.0, top), egui::pos2(r.right() + 18.0, ui.min_rect().bottom()));
    let shape = egui::epaint::RectShape::new(rect, 12.0, t.surface, Stroke::new(1.0_f32, t.border));
    ui.painter().set(idx, shape);
}

/// 说明文字（次要颜色）
fn hint_text(ui: &mut egui::Ui, text: &str) {
    let t = theme::get();
    ui.label(RichText::new(text).size(13.0 * theme::scale()).color(t.text_dim));
}

fn lang_picker(ui: &mut egui::Ui, value: &mut String) {
    ui.horizontal_wrapped(|ui| {
        for lang in ["简体中文", "繁体中文", "英语", "日语", "韩语", "法语", "德语"] {
            ui.selectable_value(value, lang.to_string(), lang);
        }
        ui.add(egui::TextEdit::singleline(value).desired_width(100.0));
    });
}

/// 快捷键编辑：输入框 + 录制按钮 + 格式检查
fn hotkey_editor(ui: &mut egui::Ui, spec: &mut String, field: HotkeyField, recording: &mut Option<HotkeyField>, optional: bool) {
    ui.horizontal(|ui| {
        if *recording == Some(field) {
            let b = egui::Button::new(RichText::new("请按下快捷键…（Esc 取消）").color(orange())).min_size(Vec2::new(230.0, 24.0));
            if ui.add(b).clicked() {
                *recording = None;
            }
        } else {
            ui.add(egui::TextEdit::singleline(spec).desired_width(170.0).hint_text(if optional { "不使用" } else { "alt+space" }));
            if ui.button("录制").clicked() {
                *recording = Some(field);
            }
            if optional && !spec.trim().is_empty() && ui.button("清空").clicked() {
                spec.clear();
            }
        }
        let s = spec.trim();
        if s.is_empty() {
            let (t, c) = if optional { ("未设置", theme::get().text_faint) } else { ("不能为空", red()) };
            ui.label(RichText::new(t).color(c));
        } else if s.parse::<HotKey>().is_ok() {
            ui.label(RichText::new("有效").color(green()));
        } else {
            ui.label(RichText::new("格式不对").color(red()));
        }
    });
}

fn spec_from(m: &Modifiers, key: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if m.ctrl {
        parts.push("ctrl");
    }
    if m.alt {
        parts.push("alt");
    }
    if m.shift {
        parts.push("shift");
    }
    if m.mac_cmd || (m.command && !m.ctrl) {
        parts.push("cmd");
    }
    parts.push(key);
    parts.join("+")
}

/// egui 按键 → 全局快捷键字符串里的按键名
fn key_token(k: Key) -> Option<&'static str> {
    let s = match k {
        Key::A => "a",
        Key::B => "b",
        Key::C => "c",
        Key::D => "d",
        Key::E => "e",
        Key::F => "f",
        Key::G => "g",
        Key::H => "h",
        Key::I => "i",
        Key::J => "j",
        Key::K => "k",
        Key::L => "l",
        Key::M => "m",
        Key::N => "n",
        Key::O => "o",
        Key::P => "p",
        Key::Q => "q",
        Key::R => "r",
        Key::S => "s",
        Key::T => "t",
        Key::U => "u",
        Key::V => "v",
        Key::W => "w",
        Key::X => "x",
        Key::Y => "y",
        Key::Z => "z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "f1",
        Key::F2 => "f2",
        Key::F3 => "f3",
        Key::F4 => "f4",
        Key::F5 => "f5",
        Key::F6 => "f6",
        Key::F7 => "f7",
        Key::F8 => "f8",
        Key::F9 => "f9",
        Key::F10 => "f10",
        Key::F11 => "f11",
        Key::F12 => "f12",
        Key::F13 => "f13",
        Key::F14 => "f14",
        Key::F15 => "f15",
        Key::F16 => "f16",
        Key::F17 => "f17",
        Key::F18 => "f18",
        Key::F19 => "f19",
        Key::F20 => "f20",
        Key::Space => "space",
        Key::Enter => "enter",
        Key::Tab => "tab",
        Key::Backspace => "backspace",
        Key::Delete => "delete",
        Key::Home => "home",
        Key::End => "end",
        Key::PageUp => "pageup",
        Key::PageDown => "pagedown",
        Key::ArrowLeft => "left",
        Key::ArrowRight => "right",
        Key::ArrowUp => "up",
        Key::ArrowDown => "down",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Backslash => "\\",
        Key::Backtick => "`",
        _ => return None,
    };
    Some(s)
}

/// 正在运行的 .app 的路径（用 cargo run 运行时为 None）
fn bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        .map(Path::to_path_buf)
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn add_login_item(app: &Path) {
    let path = applescript_escape(&app.display().to_string());
    platform::osascript(&format!(
        r#"tell application "System Events" to make login item at end with properties {{path:"{path}", hidden:true}}"#
    ));
}

fn remove_login_item(name: &str) {
    let name = applescript_escape(name);
    platform::osascript(&format!(r#"tell application "System Events" to delete (every login item whose name is "{name}")"#));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_specs_parse() {
        let mut m = Modifiers::NONE;
        m.ctrl = true;
        m.alt = true;
        for k in [Key::A, Key::Space, Key::ArrowLeft, Key::Num5, Key::F5, Key::Comma, Key::Backslash, Key::Enter] {
            let spec = spec_from(&m, key_token(k).unwrap());
            assert!(spec.parse::<HotKey>().is_ok(), "{spec}");
        }
        let mut cmd = Modifiers::NONE;
        cmd.mac_cmd = true;
        cmd.command = true;
        cmd.shift = true;
        assert_eq!(spec_from(&cmd, "k"), "shift+cmd+k");
    }

    #[test]
    fn list_ops() {
        let mut v = vec![1, 2, 3];
        let mut sel = 2;
        list_move(&mut v, &mut sel, ListOp::Up);
        assert_eq!((v.clone(), sel), (vec![1, 3, 2], 1));
        list_move(&mut v, &mut sel, ListOp::Delete);
        assert_eq!((v, sel), (vec![1, 2], 1));
    }

    #[test]
    fn snippet_roundtrip() {
        let d = SnipDraft {
            name: " a ".into(),
            keyword: ";a".into(),
            text: "1\n2".into(),
        };
        let s = d.to_snippet();
        assert_eq!(s.name, "a");
        assert_eq!(s.text.joined(), "1\n2");
    }
}
