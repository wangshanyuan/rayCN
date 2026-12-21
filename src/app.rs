//! 启动器主界面与交互逻辑

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, FontId, Key, Layout, Modifiers, Sense, Stroke, Vec2};
use global_hotkey::hotkey::{Code, HotKey, Modifiers as HkModifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::ai::{self, AiSession, AskOptions, Phase as AiPhase, Turn};
use crate::apps::{self, AppEntry};
use crate::clipboard::{self, ClipHistory, ClipKind, ClipOptions};
use crate::convert::Converter;
use crate::custom::{self, ItemCustom, Quicklink};
use crate::config::Config;
use crate::dictation::{self, Dictation, Phase as DictPhase};
use crate::file_index::{self, FileIndex, Query as FileQuery};
use crate::files::{self, FileHit, FileSearcher, Mode as FileMode, Sort as FileSort};
use crate::icons::{emoji_key, is_emoji_key, IconStore};
use crate::matcher::{build_keys, Matcher};
use crate::model::{Action, Candidate, Item, Kind};
use crate::panel::{self, ActionPanel, PanelAction, PanelOp};
use crate::scripts::{self, ArgKind, Mode as ScriptMode, Runner as ScriptRunner, Script, ScriptStore};
use crate::settings::{self, Outcome as SettingsOutcome, Request as SettingsRequest, SettingsUi, Tab, Target};
use crate::shell::{self, ShellRunner, Status as ShellStatus};
use crate::snippets::{self, Snippet, SnippetStore};
use crate::usage::Usage;
use crate::window::{self, Layout as WinLayout};
use crate::kb::{self, KbSearcher, KbSettings};
use crate::ocr::{self, OcrResult, OcrRunner};
use crate::{calc, commands, emoji, fonts, keytap, platform, theme, tray, web};

const ROW_H: f32 = 50.0;
const SEARCH_H: f32 = 60.0;
const FOOTER_H: f32 = 34.0;
const COMPACT_ROW_H: f32 = 22.0;
/// 停止输入多久后自动翻译
const TRANSLATE_DELAY: Duration = Duration::from_millis(650);
/// 命令输出最多显示的行数（复制全部输出不受限制）
const SHELL_SHOW_LINES: usize = 1000;
const SEARCH_ID: &str = "raycn-search";

pub fn own_pid() -> i32 {
    std::process::id() as i32
}

/// 在快捷键回调、菜单栏回调和界面之间共享的状态
#[derive(Clone)]
pub struct Shared {
    pub ctx: egui::Context,
    show: Arc<AtomicBool>,
    /// 唤起 RayCN 之前的前台应用（窗口管理、自动粘贴的目标）
    prev_pid: Arc<AtomicI32>,
    pending_query: Arc<Mutex<Option<String>>>,
    rescan: Arc<AtomicBool>,
    /// 显示后自动开始听写
    start_dictation: Arc<AtomicBool>,
    /// 显示后打开设置窗口
    open_settings: Arc<AtomicBool>,
    /// 截图完成，显示后开始识别
    captured: Arc<Mutex<Option<Captured>>>,
}

/// 刚截好的图
struct Captured {
    path: PathBuf,
    translate: bool,
    /// 没有「屏幕录制」权限（截到的可能只有桌面背景）
    no_permission: bool,
}

impl Shared {
    fn new(ctx: egui::Context) -> Self {
        Self {
            ctx,
            show: Arc::new(AtomicBool::new(false)),
            prev_pid: Arc::new(AtomicI32::new(0)),
            pending_query: Arc::new(Mutex::new(None)),
            rescan: Arc::new(AtomicBool::new(false)),
            start_dictation: Arc::new(AtomicBool::new(false)),
            open_settings: Arc::new(AtomicBool::new(false)),
            captured: Arc::new(Mutex::new(None)),
        }
    }

    fn remember_frontmost(&self) {
        let pid = platform::frontmost_pid();
        if pid > 0 && pid != own_pid() {
            self.prev_pid.store(pid, Ordering::SeqCst);
        }
    }

    /// 显示启动器；`query` 为打开后预填的搜索内容
    pub fn show_with(&self, query: Option<String>) {
        if !platform::is_frontmost() {
            self.remember_frontmost();
        }
        if let Some(q) = query {
            if let Ok(mut g) = self.pending_query.lock() {
                *g = Some(q);
            }
        }
        self.show.store(true, Ordering::SeqCst);
        platform::show();
        self.ctx.request_repaint();
    }

    pub fn toggle(&self) {
        if platform::is_frontmost() {
            platform::hide();
        } else {
            self.show_with(None);
        }
    }

    /// 打开设置窗口
    pub fn open_settings(&self) {
        self.open_settings.store(true, Ordering::SeqCst);
        self.show_with(None);
    }

    /// 打开 RayCN 并开始听写
    pub fn dictate(&self) {
        self.start_dictation.store(true, Ordering::SeqCst);
        self.show_with(Some("dt ".to_string()));
    }

    /// 复制前一个应用中选中的文字（模拟 Cmd+C），然后打开翻译
    pub fn translate_selection(&self) {
        if platform::is_frontmost() {
            self.show_with(Some("fy ".to_string()));
            return;
        }
        let before = platform::pasteboard_state().0;
        keytap::post_key(keytap::KEY_C, keytap::FLAG_CMD);
        let mut text = None;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(25));
            if platform::pasteboard_state().0 != before {
                text = platform::read_text();
                break;
            }
        }
        let q = match text {
            Some(t) if !t.trim().is_empty() => format!("fy {}", t.split_whitespace().collect::<Vec<_>>().join(" ")),
            _ => "fy ".to_string(),
        };
        self.show_with(Some(q));
    }

    /// 截图识别文字 / 截图翻译：框选区域后打开 RayCN 显示结果。
    /// `from_launcher` = 在 RayCN 里触发的（要等窗口隐藏后再截图）
    pub fn screenshot(&self, translate: bool, from_launcher: bool) {
        static BUSY: AtomicBool = AtomicBool::new(false);
        if BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut wait = from_launcher;
        if platform::is_frontmost() {
            platform::hide();
            wait = true;
        } else {
            self.remember_frontmost();
        }
        let shared = self.clone();
        std::thread::spawn(move || {
            if wait {
                // 等 RayCN 的窗口消失，免得被截进去
                std::thread::sleep(Duration::from_millis(300));
            }
            let no_permission = !ocr::screen_capture_allowed();
            let r = ocr::capture();
            BUSY.store(false, Ordering::SeqCst);
            match r {
                Ok(Some(path)) => {
                    if let Ok(mut g) = shared.captured.lock() {
                        *g = Some(Captured {
                            path,
                            translate,
                            no_permission,
                        });
                    }
                    // 显示窗口要回到主线程做，在这个线程里调用 AppKit 会直接崩溃（trace trap）
                    platform::run_on_main(move || shared.show_with(None));
                }
                // 按了 Esc
                Ok(None) => {}
                Err(e) => platform::notify("RayCN 截图", &e),
            }
        });
    }

    pub fn request_rescan(&self) {
        self.rescan.store(true, Ordering::SeqCst);
        self.ctx.request_repaint();
    }
}

#[derive(Clone)]
enum HotAction {
    Toggle,
    Window(WinLayout),
    Query(String),
    TranslateSelection,
    Dictate,
    /// 截图识别文字（true = 截图翻译）
    Screenshot(bool),
    /// 应用快捷键：打开 / 隐藏
    ToggleApp(PathBuf),
    /// 直接执行（动作, 名称；不能直接执行的会打开 RayCN 并填入名称）
    Run(Action, String),
    /// 插入文本片段
    Snippet(String),
    /// 打开快捷链接（不需要输入内容的）
    Quicklink(Quicklink),
    /// 在后台运行脚本，用通知显示结果
    Script(Script, ScriptRunner),
}

/// 脚本参数输入状态
struct ArgMode {
    /// scripts.list 里的序号
    script: usize,
    values: Vec<String>,
    /// 正在输入第几个参数
    cur: usize,
}

pub struct LauncherApp {
    cfg: Config,
    ctx: egui::Context,
    shared: Shared,

    query: String,
    last_query: String,
    items: Vec<Item>,
    selected: usize,
    scroll_to_selected: bool,
    cursor_to_end: bool,

    candidates: Vec<Candidate>,
    app_count: usize,
    apps_rx: Option<mpsc::Receiver<Vec<AppEntry>>>,
    matcher: Matcher,
    usage: Usage,
    files: FileSearcher,
    file_gen_seen: u64,
    /// 自建文件索引
    file_index: Arc<FileIndex>,
    index_version_seen: u64,
    /// 主搜索里顺带显示的文件
    quick_files: FileSearcher,
    quick_gen_seen: u64,
    file_sort: FileSort,
    /// 文件搜索模式下底栏显示的统计信息
    file_status: Option<String>,
    icons: IconStore,
    clip: Option<ClipHistory>,
    converter: Converter,
    conv_version_seen: u64,
    /// 到时间后刷新一次列表（退出应用后更新运行中的应用列表）
    refresh_at: Option<Instant>,
    shell: ShellRunner,
    shell_version_seen: u64,
    snippets: SnippetStore,
    /// 文本片段的搜索候选（与 snippets.list 一一对应）
    snippet_cands: Vec<Candidate>,
    /// AI 命令的搜索候选（与 cfg.ai_commands 一一对应）
    ai_cmd_cands: Vec<Candidate>,
    /// 快捷链接的搜索候选
    quicklink_cands: Vec<Candidate>,
    /// 别名 / 置顶 / 快捷键（按结果 id）
    prefs: HashMap<String, ItemCustom>,
    /// 脚本命令
    scripts: ScriptStore,
    script_cands: Vec<Candidate>,
    scripts_version_seen: u64,
    /// 运行 fullOutput 脚本（输出显示在列表里）
    script_runner: ShellRunner,
    script_runner_seen: u64,
    /// 正在显示输出的脚本：(名称, 序号, 命令行)
    script_output: Option<(String, usize, String)>,
    arg_mode: Option<ArgMode>,
    /// 动作面板（Cmd+K）
    panel: Option<ActionPanel>,
    /// 正在打开的快速预览：(进程号, 开始时间)
    quick_look: Option<(i32, Instant)>,
    chat: AiSession,
    chat_version_seen: u64,
    /// 知识库检索（kbs 关键词）
    kb_search: KbSearcher,
    kb_version_seen: u64,
    /// 文字识别（截图 / 图片）：结果在输入框为空时显示
    ocr: Option<OcrView>,
    ocr_runner: OcrRunner,
    ocr_version_seen: u64,
    /// 当前选中的模型（cfg.ai_providers 的序号）
    ai_provider: usize,
    trans: AiSession,
    trans_version_seen: u64,
    /// 等待自动翻译：(key, 原文, 目标语言, 开始等待的时间)
    trans_pending: Option<(String, String, String, Instant)>,
    dictation: Dictation,
    dict_version_seen: u64,

    hotkey_manager: Option<GlobalHotKeyManager>,
    /// 当前已注册的全局快捷键（修改设置时先全部注销再重新注册）
    hotkeys: Vec<HotKey>,
    /// 设置窗口里录制快捷键时，暂时注销全局快捷键
    hotkeys_paused: bool,
    tray: Option<tray_icon::TrayIcon>,
    hotkey_label: String,
    settings: Option<SettingsUi>,

    error: Option<String>,
    status: String,
    /// 关闭窗口时保留的搜索（在 cfg.keep_search_secs 内再打开会恢复）
    kept: Option<KeptSearch>,
    /// 下一帧把搜索框里的文字全选（恢复上次搜索后，直接输入就会替换）
    select_all_query: bool,
    /// 正在等待二次确认的危险命令 id
    confirm: Option<String>,
    was_focused: bool,
}

impl LauncherApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::sync(&ctx, &cfg);

        let mut error = None;
        if fonts::install(&ctx, cfg.font_path.as_deref()).is_none() {
            error = Some("未找到中文字体，请在配置文件中设置 font_path".to_string());
        }

        let shared = Shared::new(ctx.clone());
        shared.remember_frontmost();

        let snippet_store = SnippetStore::load();
        let scripts = ScriptStore::new(
            scripts::resolve_dirs(&cfg.script_dirs),
            ScriptRunner::new(&cfg.shell, &cfg.shell_args, cfg.shell_timeout_secs),
        );
        let script_runner = ShellRunner::new(&cfg.shell, &cfg.shell_args, cfg.shell_timeout_secs);
        let (manager, mut hotkey_err) = create_hotkey_manager();
        let mut hotkeys = Vec::new();
        if let Some(m) = &manager {
            let custom_keys = custom_hotkey_actions(&cfg, &snippet_store.list, &scripts.list, &scripts.runner());
            let (list, err) = register_hotkeys(m, &cfg, &custom_keys, shared.clone());
            hotkeys = list;
            hotkey_err = err;
        }
        if hotkey_err.is_some() {
            error = hotkey_err;
        }

        let tray = if cfg.tray_icon {
            match tray::create(shared.clone(), &cfg.hotkey) {
                Ok(t) => Some(t),
                Err(e) => {
                    if error.is_none() {
                        error = Some(format!("菜单栏图标创建失败：{e}"));
                    }
                    None
                }
            }
        } else {
            None
        };

        let clip = cfg.clipboard_history.then(|| ClipHistory::start(clip_options(&cfg)));
        let converter = Converter::new(&cfg.currency_default, &cfg.ai_proxy);

        // 不显示 Dock 图标，并把窗口带到最前
        platform::set_accessory();
        platform::show();

        let hotkey_label = cfg.hotkey.clone();
        let file_index = FileIndex::new();
        if cfg.file_index {
            file_index.start(file_roots(&cfg), &cfg.file_exclude, index_options(&cfg), &ctx);
        }
        // 知识库在网络盘上时，先在后台同步到本机缓存
        kb::prewarm(&KbSettings::from_config(&cfg));
        let files = FileSearcher::new(file_roots(&cfg), cfg.file_fallback_scan, file_index.clone());
        let quick_files = FileSearcher::new(file_roots(&cfg), false, file_index.clone());
        let file_sort = FileSort::from_config(&cfg.file_sort);
        let shell = ShellRunner::new(&cfg.shell, &cfg.shell_args, cfg.shell_timeout_secs);

        let ai_provider = cfg
            .ai_providers
            .iter()
            .position(|p| p.name == cfg.ai_default)
            .unwrap_or(0);
        snippets::set_restore_clipboard(cfg.snippet_restore_clipboard);
        if cfg.snippet_auto_expand {
            keytap::set_keywords(snippet_store.keywords());
            keytap::start();
        }
        if error.is_none() {
            error = snippet_store.error.clone();
        }
        let mut app = Self {
            cfg,
            ctx,
            shared,
            query: String::new(),
            last_query: String::new(),
            items: Vec::new(),
            selected: 0,
            scroll_to_selected: false,
            cursor_to_end: false,
            candidates: commands::all(),
            app_count: 0,
            apps_rx: None,
            matcher: Matcher::new(),
            usage: Usage::load(),
            files,
            file_gen_seen: 0,
            file_index,
            index_version_seen: 0,
            quick_files,
            quick_gen_seen: 0,
            file_sort,
            file_status: None,
            icons: IconStore::new(),
            clip,
            converter,
            conv_version_seen: 0,
            refresh_at: None,
            shell,
            shell_version_seen: 0,
            snippets: snippet_store,
            snippet_cands: Vec::new(),
            ai_cmd_cands: Vec::new(),
            quicklink_cands: Vec::new(),
            prefs: HashMap::new(),
            scripts,
            script_cands: Vec::new(),
            scripts_version_seen: 0,
            script_runner,
            script_runner_seen: 0,
            script_output: None,
            arg_mode: None,
            panel: None,
            quick_look: None,
            chat: AiSession::new(),
            chat_version_seen: 0,
            kb_search: KbSearcher::new(),
            kb_version_seen: 0,
            ocr: None,
            ocr_runner: OcrRunner::new(),
            ocr_version_seen: 0,
            ai_provider,
            trans: AiSession::new(),
            trans_version_seen: 0,
            trans_pending: None,
            dictation: Dictation::new(),
            dict_version_seen: 0,
            hotkey_manager: manager,
            hotkeys,
            hotkeys_paused: false,
            tray,
            hotkey_label,
            settings: None,
            error,
            status: "正在扫描应用…".into(),
            kept: None,
            select_all_query: false,
            confirm: None,
            was_focused: false,
        };
        app.rebuild_snippet_cands();
        app.rebuild_ai_cmd_cands();
        app.rebuild_quicklink_cands();
        app.rebuild_script_cands();
        app.rebuild_prefs();
        app.start_scan();
        app.refresh();
        app
    }

    // ───────────────────────── 后台任务 ─────────────────────────

    fn start_scan(&mut self) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let apps = apps::scan();
            let _ = tx.send(apps);
            ctx.request_repaint();
        });
        self.apps_rx = Some(rx);
    }

    fn rebuild_candidates(&mut self, apps: Vec<AppEntry>) {
        self.app_count = apps.len();
        if self.cfg.show_icons {
            let paths: Vec<PathBuf> = apps.iter().map(|a| a.path.clone()).collect();
            self.icons.load(paths, &self.ctx);
        }
        let mut list: Vec<Candidate> = apps
            .into_iter()
            .map(|a| {
                let id = format!("app:{}", a.path.display());
                let sub = pretty_path(&a.path);
                let icon = a.path.clone();
                Candidate {
                    item: Item::new(id, a.name, sub, Kind::App, Action::Open(a.path)).with_icon(icon),
                    keys: a.keys,
                }
            })
            .collect();
        list.extend(commands::all());
        self.candidates = list;
    }

    fn rebuild_snippet_cands(&mut self) {
        self.snippet_cands = self
            .snippets
            .list
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut names: Vec<&str> = vec![s.name.as_str()];
                if !s.keyword.is_empty() {
                    names.push(s.keyword.as_str());
                }
                Candidate {
                    keys: build_keys(&names),
                    item: snippet_item(i, s),
                }
            })
            .collect();
    }

    fn rebuild_ai_cmd_cands(&mut self) {
        self.ai_cmd_cands = self
            .cfg
            .ai_commands
            .iter()
            .enumerate()
            .map(|(i, c)| Candidate {
                keys: build_keys(&[c.name.as_str(), "ai"]),
                item: Item::new(
                    format!("ai:cmd:{}", c.name),
                    c.name.clone(),
                    format!("AI 处理剪贴板文本 · {}", snippets::preview(&c.prompt)),
                    Kind::Ai,
                    Action::AiCommand(i),
                )
                .with_badge("AI"),
            })
            .collect();
    }

    fn rebuild_quicklink_cands(&mut self) {
        self.quicklink_cands = self
            .cfg
            .quicklinks
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.name.trim().is_empty())
            .map(|(i, l)| {
                let mut names: Vec<&str> = vec![l.name.as_str()];
                if !l.keyword.trim().is_empty() {
                    names.push(l.keyword.trim());
                }
                Candidate {
                    keys: build_keys(&names),
                    item: Item::new(l.id(), l.name.clone(), l.describe(), Kind::Link, Action::OpenQuicklink(i, String::new()))
                        .with_badge("链"),
                }
            })
            .collect();
    }

    fn rebuild_script_cands(&mut self) {
        let icon_paths: Vec<PathBuf> = self.scripts.list.iter().filter_map(|s| s.icon_path.clone()).collect();
        if !icon_paths.is_empty() {
            let ctx = self.ctx.clone();
            self.icons.load_images(icon_paths, &ctx);
        }
        self.script_cands = self
            .scripts
            .list
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut names: Vec<&str> = vec![s.title.as_str()];
                if !s.package.is_empty() {
                    names.push(s.package.as_str());
                }
                let badge = if s.icon_text.is_some() { String::new() } else { "脚".into() };
                let mut item = Item::new(s.id(), s.title.clone(), s.describe(), Kind::Script, Action::RunScript(i)).with_badge(badge);
                // 图片图标优先，其次 Emoji 图标（画成彩色图片）
                item.icon = s.icon_path.clone().or_else(|| s.icon_text.as_deref().map(emoji_key));
                if s.needs_confirmation {
                    item = item.dangerous();
                }
                Candidate {
                    keys: build_keys(&names),
                    item,
                }
            })
            .collect();
    }

    /// 内联脚本：把最新的输出显示在副标题里
    fn fill_inline(&self, items: &mut [Item]) {
        for it in items.iter_mut() {
            if let Action::RunScript(i) = it.action {
                if let Some((text, ok)) = self.scripts.inline_text(i, &self.ctx) {
                    it.subtitle = if ok { text } else { format!("出错：{text}") };
                }
            }
        }
    }

    // ───────────────────────── 脚本参数 / 运行 ─────────────────────────

    fn sync_arg_value(&mut self) {
        if let Some(m) = &mut self.arg_mode {
            if let Some(s) = self.scripts.list.get(m.script) {
                if s.args.get(m.cur).is_some_and(|a| a.kind != ArgKind::Dropdown) {
                    m.values[m.cur] = self.query.clone();
                }
            }
        }
    }

    /// 切到第 k 个参数
    fn arg_goto(&mut self, k: usize) {
        let Some(m) = &mut self.arg_mode else { return };
        let Some(s) = self.scripts.list.get(m.script) else { return };
        if k >= s.args.len() {
            return;
        }
        m.cur = k;
        self.query = if s.args[k].kind == ArgKind::Dropdown { String::new() } else { m.values[k].clone() };
        self.last_query = self.query.clone();
        self.cursor_to_end = true;
        self.selected = 0;
        self.refresh();
    }

    /// 参数输入里按回车：下一个参数，最后一个就运行。返回是否需要隐藏窗口
    fn arg_enter(&mut self) -> bool {
        self.sync_arg_value();
        let Some(m) = self.arg_mode.as_ref() else { return false };
        let (i, cur, values) = (m.script, m.cur, m.values.clone());
        let Some(s) = self.scripts.list.get(i).cloned() else {
            self.arg_mode = None;
            return false;
        };
        if cur + 1 < s.args.len() {
            self.arg_goto(cur + 1);
            return false;
        }
        if let Some(k) = (0..s.args.len()).find(|&k| !s.args[k].optional && values[k].trim().is_empty()) {
            let name = if s.args[k].placeholder.is_empty() { format!("参数 {}", k + 1) } else { s.args[k].placeholder.clone() };
            self.status = format!("请填写「{name}」");
            self.arg_goto(k);
            return false;
        }
        self.arg_mode = None;
        let args = s.prepare_args(&values);
        self.run_script(i, args, false)
    }

    fn script_arg_items(&self) -> Vec<Item> {
        let Some(m) = &self.arg_mode else { return Vec::new() };
        let Some(s) = self.scripts.list.get(m.script) else { return Vec::new() };
        let Some(cur) = s.args.get(m.cur) else { return Vec::new() };
        let n = s.args.len();
        let summary: Vec<String> = s
            .args
            .iter()
            .enumerate()
            .map(|(k, arg)| {
                let v = &m.values[k];
                let shown = match arg.kind {
                    ArgKind::Password if !v.is_empty() => "*".repeat(v.chars().count().min(12)),
                    ArgKind::Dropdown => arg.options.iter().find(|o| o.1 == *v).map(|o| o.0.clone()).unwrap_or_else(|| v.clone()),
                    _ => v.clone(),
                };
                let name = if arg.placeholder.is_empty() { format!("参数{}", k + 1) } else { arg.placeholder.clone() };
                let shown = if shown.is_empty() { "（空）".to_string() } else { shown };
                if k == m.cur {
                    format!("【{name}：{shown}】")
                } else {
                    format!("{name}：{shown}")
                }
            })
            .collect();
        let badge = "脚";
        let mut items = Vec::new();
        if cur.kind == ArgKind::Dropdown {
            let f = self.query.trim().to_lowercase();
            let chosen = &m.values[m.cur];
            for (j, (title, value)) in cur.options.iter().enumerate() {
                if !f.is_empty() && !title.to_lowercase().contains(&f) && !value.to_lowercase().contains(&f) {
                    continue;
                }
                let sub = if value == chosen && !chosen.is_empty() { "已选择".to_string() } else { String::new() };
                items.push(
                    Item::new(format!("script:arg:opt:{j}"), title.clone(), sub, Kind::Script, Action::ScriptArgChoose(value.clone()))
                        .with_badge("选"),
                );
            }
        }
        let title = if m.cur + 1 >= n {
            format!("运行「{}」", s.title)
        } else {
            format!("下一个参数（{}/{}）", m.cur + 2, n)
        };
        items.push(Item::new("script:arg:go", title, summary.join(" · "), Kind::Script, Action::ScriptArgEnter).with_badge(badge));
        items
    }

    fn script_arg_status(&self) -> String {
        let Some(m) = &self.arg_mode else { return String::new() };
        let Some(s) = self.scripts.list.get(m.script) else { return String::new() };
        let Some(a) = s.args.get(m.cur) else { return String::new() };
        let need = if a.optional { "可选" } else { "必填" };
        format!("参数 {}/{} · {need} · Tab 下一个 · Shift+Tab 上一个 · Esc 取消", m.cur + 1, s.args.len())
    }

    /// 运行脚本。返回是否需要隐藏窗口
    fn run_script(&mut self, i: usize, args: Vec<String>, in_terminal: bool) -> bool {
        let Some(s) = self.scripts.list.get(i).cloned() else {
            self.status = "这个脚本已经不存在了".into();
            return false;
        };
        let cmd = s.command_line(&args);
        if in_terminal {
            shell::run_in_terminal(&cmd, &self.cfg.terminal);
            return true;
        }
        match s.mode {
            ScriptMode::FullOutput => {
                let ctx = self.ctx.clone();
                self.script_runner.run_quiet(&cmd, &ctx);
                self.script_output = Some((s.title.clone(), i, cmd));
                self.query.clear();
                self.last_query.clear();
                self.selected = 0;
                self.refresh();
                false
            }
            ScriptMode::Silent => {
                self.scripts.run_background(i, args, true, &self.ctx);
                true
            }
            ScriptMode::Compact | ScriptMode::Inline => {
                self.status = format!("正在运行「{}」…", s.title);
                self.scripts.run_background(i, args, false, &self.ctx);
                false
            }
        }
    }

    fn script_output_items(&self) -> Vec<Item> {
        let Some((title, idx, cmd)) = &self.script_output else { return Vec::new() };
        let Some(run) = self.script_runner.view().filter(|r| r.cmd == *cmd) else {
            return vec![hint(&format!("「{title}」"), "正在启动…", Action::Nothing)];
        };
        let secs = run.elapsed.as_secs_f32();
        let n = run.lines.len() + run.dropped;
        let all = run.lines.join("\n");
        let (head, sub, badge, action) = match &run.status {
            ShellStatus::Running => (format!("「{title}」运行中… {secs:.1} 秒"), "回车停止 · Esc 返回".to_string(), "运", Action::StopShell),
            ShellStatus::Exited(0) => (
                format!("「{title}」完成 · {secs:.1} 秒 · {n} 行"),
                "回车复制全部输出 · Esc 返回".to_string(),
                "完",
                Action::Copy(all),
            ),
            ShellStatus::Exited(code) => (
                format!("「{title}」失败 · 退出码 {code}"),
                "回车复制全部输出 · Esc 返回".to_string(),
                "错",
                Action::Copy(all),
            ),
            ShellStatus::TimedOut => (
                format!("「{title}」超时，已终止"),
                "可以在设置 →「运行命令」里调大超时".to_string(),
                "时",
                Action::Copy(all),
            ),
            ShellStatus::Stopped => (format!("「{title}」已停止"), "回车复制已有输出".to_string(), "停", Action::Copy(all)),
            ShellStatus::Signaled => (format!("「{title}」被系统终止"), String::new(), "错", Action::Copy(all)),
            ShellStatus::Failed(e) => (format!("无法运行：{e}"), "检查设置里的 shell".to_string(), "错", Action::Nothing),
        };
        let mut items = vec![Item::new("script:out:header", head, sub, Kind::Script, action).with_badge(badge)];
        let rerunnable = self.scripts.list.get(*idx).is_some_and(|s| s.args.is_empty());
        if run.status != ShellStatus::Running && rerunnable {
            items.push(Item::new("script:out:again", "再运行一次", "", Kind::Script, Action::RunScript(*idx)).with_badge("重"));
        }
        let skip = run.lines.len().saturating_sub(SHELL_SHOW_LINES);
        for (k, line) in run.lines.into_iter().enumerate().skip(skip) {
            let t = if line.is_empty() { " ".to_string() } else { line.clone() };
            items.push(Item::new(format!("script:out:{k}"), t, "", Kind::Shell, Action::Copy(line)).as_compact());
        }
        if n == 0 && run.status != ShellStatus::Running {
            items.push(hint("（没有输出）", "", Action::Nothing).as_compact());
        }
        items
    }

    // ───────────────────────── 快速预览 ─────────────────────────

    /// 打开快速预览。预览窗口出现后先把它激活到最前面，再隐藏 RayCN
    /// （先隐藏的话，系统会把之前的应用切回前台，预览窗口就被压在后面了）
    fn start_quick_look(&mut self, path: &Path) {
        self.panel = None;
        match platform::quick_look(path) {
            Some(pid) => {
                self.quick_look = Some((pid, Instant::now()));
                // 等待期间 RayCN 不要挡在预览窗口上面
                self.ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
                self.ctx.request_repaint_after(Duration::from_millis(30));
            }
            None => self.status = "无法打开快速预览（qlmanage 启动失败）".into(),
        }
    }

    fn poll_quick_look(&mut self) {
        let Some((pid, since)) = self.quick_look else { return };
        let activated = platform::activate_pid(pid);
        let timeout = since.elapsed() > Duration::from_millis(2500);
        if activated || timeout {
            self.quick_look = None;
            self.hide();
            self.ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            if !activated {
                platform::bring_to_front_later(pid);
            }
        } else {
            self.ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    // ───────────────────────── 动作面板 ─────────────────────────

    fn open_panel(&mut self, idx: usize) {
        let Some(item) = self.items.get(idx).cloned() else { return };
        let actions = self.panel_actions(&item);
        if actions.is_empty() {
            self.status = "这一项没有更多操作".into();
            return;
        }
        self.selected = idx;
        self.panel = Some(ActionPanel::new(item, actions));
    }

    fn panel_actions(&self, item: &Item) -> Vec<PanelAction> {
        let mut v: Vec<PanelAction> = Vec::new();
        if matches!(item.action, Action::Nothing) {
            return v;
        }
        let primary = match &item.action {
            Action::Open(p) if is_app_path(p) => "打开应用",
            Action::Open(p) if p.is_dir() => "打开文件夹",
            Action::Copy(_) => "复制",
            Action::Paste(_) | Action::PasteClip(_) => "粘贴到前一个应用",
            Action::InsertSnippet(_) => "插入到前一个应用",
            Action::RunShell(_) | Action::RunScript(_) => "运行",
            Action::QuitApp(..) => "退出应用",
            Action::Cloud(crate::cloud::Op::Restore { .. }) => "恢复（当前内容会先存成历史版本）",
            Action::Open(_) | Action::OpenUrl(_) | Action::OpenQuicklink(..) | Action::SetQuery(_) => "打开",
            _ => "执行",
        };
        let mut first = PanelAction::new(primary, "回车", PanelOp::Primary);
        if item.dangerous {
            first = first.danger();
        }
        v.push(first);
        let secondary = match &item.action {
            Action::Open(_) => Some("在访达中显示"),
            Action::Paste(_) | Action::PasteClip(_) | Action::InsertSnippet(_) => Some("仅复制"),
            Action::RunShell(_) => Some("在终端中运行"),
            Action::RunScript(i) if self.scripts.list.get(*i).is_some_and(|s| !s.has_required_args()) => Some("在终端中运行"),
            Action::QuitApp(..) => Some("强制退出"),
            Action::Cloud(crate::cloud::Op::Restore { .. }) => Some("恢复成副本"),
            _ => None,
        };
        if let Some(t) = secondary {
            v.push(PanelAction::new(t, "Cmd+回车", PanelOp::Secondary));
        }

        let text_actions = |v: &mut Vec<PanelAction>, s: &str, can_paste: bool, can_copy: bool| {
            if s.trim().is_empty() {
                return;
            }
            if can_paste {
                v.push(PanelAction::new("粘贴到前一个应用", "", panel::run(Action::Paste(s.to_string()))));
            }
            if can_copy {
                v.push(PanelAction::new("复制", "", panel::run(Action::Copy(s.to_string()))));
            }
            let short: String = clipboard::one_line(s).chars().take(40).collect();
            v.push(PanelAction::new("问 AI", "", panel::run(Action::AskAi(short, s.to_string(), true))));
            v.push(PanelAction::new("翻译", "", panel::run(Action::SetQuery(format!("fy {}", clipboard::one_line(s))))));
        };
        let url_actions = |v: &mut Vec<PanelAction>, url: &str| {
            v.push(PanelAction::new("复制链接", "", panel::run(Action::Copy(url.to_string()))));
            for (name, path) in BROWSERS {
                if Path::new(path).exists() {
                    v.push(PanelAction::new(
                        format!("用 {name} 打开"),
                        "",
                        panel::run(Action::Exec("open".into(), vec!["-a".into(), name.to_string(), url.to_string()])),
                    ));
                }
            }
        };

        match &item.action {
            Action::Open(p) => {
                // lazydrive 网盘里的文件
                if let Some(rel) = crate::cloud::rel_of(p) {
                    let st = crate::cloud::state_of(p);
                    let dir = crate::cloud::is_dir(p);
                    if st == Some('p') {
                        v.push(PanelAction::new("取消保持离线", "", panel::run(Action::Cloud(crate::cloud::Op::Unpin(rel.clone())))));
                    } else {
                        let t = if dir { "保持离线（下载文件夹里的所有文件）" } else { "保持离线（下载并一直留在本地）" };
                        v.push(PanelAction::new(t, "", panel::run(Action::Cloud(crate::cloud::Op::Pin(rel.clone())))));
                    }
                    if dir || matches!(st, Some('c') | Some('p')) {
                        v.push(PanelAction::new("释放本地空间（只留文件名）", "", panel::run(Action::Cloud(crate::cloud::Op::Evict(rel.clone())))));
                    }
                    if !dir {
                        v.push(PanelAction::new(
                            "历史版本…",
                            "",
                            panel::run(Action::SetQuery(format!("{}{rel}", crate::cloud::VERSIONS_PREFIX))),
                        ));
                    }
                }
                let app = is_app_path(p);
                v.push(PanelAction::new("快速预览", "Cmd+Y", PanelOp::QuickLook(p.clone())));
                if !app && !p.is_dir() {
                    v.push(PanelAction::new("用其他应用打开…", "", PanelOp::OpenWithMenu(p.clone())));
                }
                v.push(PanelAction::new("复制路径", "Shift+Cmd+C", panel::run(Action::Copy(p.display().to_string()))));
                if let Some(name) = p.file_name() {
                    v.push(PanelAction::new("复制名称", "", panel::run(Action::Copy(name.to_string_lossy().to_string()))));
                }
                v.push(PanelAction::new("复制文件（可以在访达里粘贴）", "", PanelOp::CopyFiles(vec![p.clone()])));
                if ocr::is_image_path(p) {
                    v.push(PanelAction::new("识别图片里的文字", "", panel::run(Action::OcrImage(p.clone(), false))));
                    v.push(PanelAction::new("翻译图片里的文字", "", panel::run(Action::OcrImage(p.clone(), true))));
                }
                let dir = if p.is_dir() && !app { p.clone() } else { p.parent().map(Path::to_path_buf).unwrap_or_else(|| p.clone()) };
                v.push(PanelAction::new(
                    format!("在{}中打开所在文件夹", terminal_name(&self.cfg.terminal)),
                    "",
                    panel::run(Action::Exec(
                        "open".into(),
                        vec!["-a".into(), terminal_app(&self.cfg.terminal).into(), dir.display().to_string()],
                    )),
                ));
                v.push(PanelAction::new("显示简介", "", panel::run(Action::Osascript(finder_info_script(p)))));
                if app {
                    if let Some(r) = platform::running_apps().into_iter().find(|r| r.path.as_deref() == Some(p.as_path())) {
                        v.push(PanelAction::new("退出应用", "", panel::run(Action::QuitApp(r.pid, r.name.clone()))));
                    }
                }
                v.push(PanelAction::new("移到废纸篓", "", panel::run(Action::Osascript(finder_trash_script(p)))).danger());
            }
            Action::OpenUrl(u) => url_actions(&mut v, u),
            Action::OpenQuicklink(i, arg) => {
                if let Some(l) = self.cfg.quicklinks.get(*i) {
                    if !l.needs_query() || !arg.is_empty() {
                        let t = l.target(arg);
                        if custom::is_url(&t) {
                            url_actions(&mut v, &t);
                        } else {
                            v.push(PanelAction::new("复制路径", "", panel::run(Action::Copy(t))));
                        }
                    }
                    v.push(PanelAction::new("编辑快捷链接", "", panel::run(Action::OpenSettings(Tab::Quicklinks))));
                }
            }
            Action::Copy(s) => text_actions(&mut v, s, true, false),
            Action::Paste(s) => text_actions(&mut v, s, false, true),
            Action::PasteClip(e) => {
                match e.kind {
                    ClipKind::Text => text_actions(&mut v, &e.text, false, false),
                    ClipKind::Image => {
                        if let Some(p) = e.image_path() {
                            v.push(PanelAction::new("识别图片里的文字", "", panel::run(Action::OcrImage(p.clone(), false))));
                            v.push(PanelAction::new("翻译图片里的文字", "", panel::run(Action::OcrImage(p.clone(), true))));
                            v.push(PanelAction::new("打开图片", "", panel::run(Action::Open(p.clone()))));
                            v.push(PanelAction::new("在访达中显示图片", "", panel::run(Action::Exec("open".into(), vec!["-R".into(), p.display().to_string()]))));
                        }
                    }
                    ClipKind::Files => {
                        if let Some(f) = e.files.first() {
                            v.push(PanelAction::new("在访达中显示", "", panel::run(Action::Exec("open".into(), vec!["-R".into(), f.clone()]))));
                        }
                        v.push(PanelAction::new("复制路径", "", panel::run(Action::Copy(e.files.join("\n")))));
                    }
                }
                v.push(PanelAction::new("删除这条记录", "Cmd+Delete", panel::run(Action::DeleteClip(e.clone()))));
            }
            Action::InsertSnippet(_) => v.push(PanelAction::new("管理文本片段", "", panel::run(Action::OpenSettings(Tab::Snippets)))),
            Action::RunShell(cmd) => v.push(PanelAction::new("复制命令", "", panel::run(Action::Copy(cmd.clone())))),
            Action::RunScript(i) => {
                if let Some(s) = self.scripts.list.get(*i) {
                    let path = s.path.display().to_string();
                    v.push(PanelAction::new("编辑脚本", "", panel::run(Action::Exec("open".into(), vec!["-t".into(), path.clone()]))));
                    v.push(PanelAction::new("在访达中显示脚本", "", panel::run(Action::Exec("open".into(), vec!["-R".into(), path.clone()]))));
                    v.push(PanelAction::new("复制脚本路径", "", panel::run(Action::Copy(path))));
                }
            }
            _ => {}
        }

        if custom::customizable(&item.id) {
            let pinned = self.prefs.get(&item.id).is_some_and(|p| p.pinned);
            v.push(PanelAction::new(if pinned { "取消置顶" } else { "置顶" }, "Shift+Cmd+P", PanelOp::Pin));
            v.push(PanelAction::new("设置别名和快捷键…", "Shift+Cmd+E", PanelOp::Customize));
        }
        let has_copy_name = v.iter().any(|a| a.title == "复制名称");
        if !has_copy_name && item.kind != Kind::Hint && !item.compact && !matches!(item.action, Action::Copy(_)) && !item.title.trim().is_empty() {
            v.push(PanelAction::new("复制名称", "", panel::run(Action::Copy(item.title.clone()))));
        }
        v
    }

    fn open_with_actions(&self, path: &Path) -> Vec<PanelAction> {
        let mut v = vec![PanelAction::new("返回", "Esc", PanelOp::Back)];
        let apps = platform::apps_for_file(path);
        if apps.is_empty() {
            v.push(PanelAction::new("没有找到可以打开它的应用", "", PanelOp::Back));
        }
        for (k, app) in apps.into_iter().enumerate() {
            let name = app.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let title = if k == 0 { format!("{name}（默认）") } else { name };
            v.push(PanelAction::new(
                title,
                "",
                panel::run(Action::Exec("open".into(), vec!["-a".into(), app.display().to_string(), path.display().to_string()])),
            ));
        }
        v
    }

    fn handle_panel_keys(&mut self, ctx: &egui::Context) {
        let (up, down, enter, esc, toggle, backspace, text) = ctx.input_mut(|i| {
            let up = i.consume_key(Modifiers::NONE, Key::ArrowUp) | i.consume_key(Modifiers::CTRL, Key::P);
            let down = i.consume_key(Modifiers::NONE, Key::ArrowDown) | i.consume_key(Modifiers::CTRL, Key::N);
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            let esc = i.consume_key(Modifiers::NONE, Key::Escape);
            let toggle = i.consume_key(Modifiers::COMMAND, Key::K);
            let backspace = i.consume_key(Modifiers::NONE, Key::Backspace);
            let mut text = String::new();
            for e in &i.events {
                if let egui::Event::Text(t) = e {
                    text.push_str(t);
                }
            }
            // 面板打开时，按键不传给搜索框
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Text(_) | egui::Event::Key { .. } | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Ime(_)
                )
            });
            (up, down, enter, esc, toggle, backspace, text)
        });

        let Some(panel) = self.panel.as_mut() else { return };
        if toggle || (esc && !panel.back()) {
            self.panel = None;
            return;
        }
        if esc {
            return;
        }
        if backspace {
            if panel.filter.pop().is_none() {
                panel.back();
            } else {
                panel.selected = 0;
                panel.confirm = None;
            }
        }
        if !text.is_empty() {
            panel.filter.push_str(&text);
            panel.selected = 0;
            panel.confirm = None;
        }
        let n = panel.visible(&self.matcher).len();
        if n > 0 && (up || down) {
            panel.selected = if down { (panel.selected + 1) % n } else { (panel.selected + n - 1) % n };
            panel.scroll = true;
            panel.confirm = None;
        }
        if enter {
            let pos = panel.selected;
            self.execute_panel(pos);
        }
    }

    fn execute_panel(&mut self, pos: usize) {
        let Some(panel) = self.panel.as_mut() else { return };
        let vis = panel.visible(&self.matcher);
        let Some(&i) = vis.get(pos) else { return };
        let Some(a) = panel.action(i) else { return };
        let (op, dangerous, title) = (a.op.clone(), a.dangerous, a.title.clone());
        if dangerous && panel.confirm != Some(i) {
            panel.confirm = Some(i);
            panel.selected = pos;
            return;
        }
        let item = panel.item.clone();
        match &op {
            PanelOp::OpenWithMenu(path) => {
                let acts = self.open_with_actions(path);
                if let Some(p) = self.panel.as_mut() {
                    p.submenu("用其他应用打开", acts);
                }
                return;
            }
            PanelOp::Back => {
                if let Some(p) = self.panel.as_mut() {
                    p.back();
                }
                return;
            }
            _ => {}
        }
        self.panel = None;
        match op {
            PanelOp::Primary => self.activate_item(item, false, true),
            PanelOp::Secondary => self.activate_item(item, true, true),
            PanelOp::Run(action) => {
                let it = Item::new("panel:action", title, "", item.kind, action);
                self.activate_item(it, false, true);
            }
            PanelOp::Pin => self.toggle_pin(&item),
            PanelOp::Customize => {
                let t = self.find_item(&item.id).map(|i| i.title).unwrap_or_else(|| item.title.clone());
                self.open_settings_with(Tab::Custom, Some((item.id.clone(), t)));
            }
            PanelOp::QuickLook(p) => self.start_quick_look(&p),
            PanelOp::CopyFiles(ps) => {
                self.status = if platform::set_clipboard_files(&ps) {
                    "已复制文件，可以在访达里粘贴".into()
                } else {
                    "复制文件失败".into()
                };
            }
            PanelOp::OpenWithMenu(_) | PanelOp::Back => {}
        }
    }

    fn rebuild_prefs(&mut self) {
        self.prefs = self
            .cfg
            .item_custom
            .iter()
            .filter(|c| !c.is_empty())
            .map(|c| (c.id.clone(), c.clone()))
            .collect();
    }

    /// 所有可以搜索的候选项
    fn all_cands(&self) -> impl Iterator<Item = &Candidate> {
        self.candidates
            .iter()
            .chain(self.snippet_cands.iter())
            .chain(self.ai_cmd_cands.iter())
            .chain(self.quicklink_cands.iter())
            .chain(self.script_cands.iter())
    }

    /// 按 id 找到结果（置顶的文件也能找到）
    fn find_item(&self, id: &str) -> Option<Item> {
        if let Some(c) = self.all_cands().find(|c| c.item.id == id) {
            return Some(c.item.clone());
        }
        let path = PathBuf::from(id.strip_prefix("file:")?);
        let meta = std::fs::metadata(&path).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let hit = FileHit {
            path,
            mtime,
            size: if meta.is_dir() { 0 } else { meta.len() },
            is_dir: meta.is_dir(),
            tier: 0,
        };
        Some(file_item(hit, clipboard::now(), self.cfg.file_thumbnails))
    }

    /// 在副标题前面加上「置顶 · 别名 · 快捷键」
    fn decorate(&self, mut item: Item) -> Item {
        if let Some(p) = self.prefs.get(&item.id) {
            let mut tags: Vec<String> = Vec::new();
            if p.pinned {
                tags.push("置顶".into());
            }
            if !p.alias.trim().is_empty() {
                tags.push(format!("别名 {}", p.alias.trim()));
            }
            if !p.hotkey.trim().is_empty() {
                tags.push(p.hotkey.trim().to_string());
            }
            if !tags.is_empty() {
                item.subtitle = if item.subtitle.is_empty() {
                    tags.join(" · ")
                } else {
                    format!("{} · {}", tags.join(" · "), item.subtitle)
                };
            }
        }
        item
    }

    /// 「关键词 空格 内容」匹配快捷链接：返回 (序号, 内容)
    fn quicklink_prefix(&self, q: &str) -> Option<(usize, String)> {
        let lower = q.to_lowercase();
        for (i, l) in self.cfg.quicklinks.iter().enumerate() {
            if !l.needs_query() {
                continue;
            }
            let mut prefixes: Vec<String> = vec![l.prefix()];
            if let Some(p) = self.prefs.get(&l.id()) {
                if !p.alias.trim().is_empty() {
                    prefixes.push(p.alias.trim().to_string());
                }
            }
            if !l.keyword.trim().is_empty() && !l.name.trim().is_empty() {
                prefixes.push(l.name.trim().to_string());
            }
            for p in prefixes {
                let pl = p.to_lowercase();
                if pl.is_empty() || !lower.starts_with(&format!("{pl} ")) {
                    continue;
                }
                let arg: String = q.chars().skip(p.chars().count() + 1).collect();
                let arg = arg.trim().to_string();
                if !arg.is_empty() {
                    return Some((i, arg));
                }
            }
        }
        None
    }

    /// 置顶 / 取消置顶（直接保存到配置文件）
    fn toggle_pin(&mut self, item: &Item) {
        let title = self.find_item(&item.id).map(|i| i.title).unwrap_or_else(|| item.title.clone());
        let pinned = match self.cfg.item_custom.iter_mut().find(|c| c.id == item.id) {
            Some(c) => {
                c.pinned = !c.pinned;
                c.pinned
            }
            None => {
                self.cfg.item_custom.push(ItemCustom {
                    id: item.id.clone(),
                    title: title.clone(),
                    pinned: true,
                    ..Default::default()
                });
                true
            }
        };
        self.cfg.item_custom.retain(|c| !c.is_empty());
        self.status = match self.cfg.save() {
            Ok(()) if pinned => format!("已置顶「{title}」，会显示在首页"),
            Ok(()) => format!("已取消置顶「{title}」"),
            Err(e) => e,
        };
        self.rebuild_prefs();
        self.refresh_keep();
    }

    fn settings_targets(&self) -> Vec<Target> {
        self.all_cands()
            .filter(|c| custom::customizable(&c.item.id))
            .map(|c| Target::new(c.item.id.clone(), c.item.title.clone(), c.item.subtitle.clone(), c.item.kind.label()))
            .collect()
    }

    fn refresh_keep(&mut self) {
        let sel = self.selected;
        self.refresh();
        self.selected = sel.min(self.items.len().saturating_sub(1));
    }

    fn wrap_width(&self) -> usize {
        ((self.cfg.width - 70.0) / 7.2).max(40.0) as usize
    }

    fn provider_by_name(&self, name: &str) -> Option<&ai::AiProvider> {
        let name = name.trim();
        if name.is_empty() {
            self.cfg.ai_providers.get(self.ai_provider)
        } else {
            self.cfg.ai_providers.iter().find(|p| p.name == name)
        }
    }

    fn provider_label_for(&self, name: &str) -> String {
        match self.provider_by_name(name) {
            Some(p) => format!("{} · {}", p.name, p.model),
            None => "未配置模型".to_string(),
        }
    }

    fn ask_options(&self, name: &str, system: String) -> Result<AskOptions, String> {
        let p = self.provider_by_name(name).ok_or_else(|| {
            if self.cfg.ai_providers.is_empty() {
                "配置文件里没有 ai_providers：先添加一个大模型配置".to_string()
            } else {
                format!("找不到名为「{}」的模型配置", name.trim())
            }
        })?;
        ai::check(p)?;
        Ok(AskOptions {
            provider: p.clone(),
            system,
            proxy: self.cfg.ai_proxy.clone(),
            timeout: Duration::from_secs(self.cfg.ai_timeout_secs.max(10)),
        })
    }

    fn start_translate(&mut self, text: &str, target: &str) {
        self.trans_pending = None;
        let system = format!(
            "你是专业的翻译引擎。把用户发送的全部文本翻译成{target}。只输出译文本身，不要解释，不要加引号、前缀或注释；保留原文的换行、列表、Markdown 和代码格式。如果原文已经是{target}，就把它润色后输出。"
        );
        let name = self.cfg.translate_provider.clone();
        match self.ask_options(&name, system) {
            Ok(opts) => {
                let ctx = self.ctx.clone();
                self.trans.ask(opts, trans_key(target, text), text.to_string(), true, 0, &ctx);
            }
            Err(e) => self.status = e,
        }
    }

    fn start_dictation(&mut self) {
        let ctx = self.ctx.clone();
        let locale = self.cfg.dictation_locale.clone();
        match self.dictation.start(
            &locale,
            self.cfg.dictation_on_device_only,
            self.cfg.dictation_silence_secs,
            self.cfg.dictation_max_secs,
            &ctx,
        ) {
            Ok(()) => {
                if !dictation_query(self.query.trim_start()) {
                    self.query = "dt ".into();
                    self.cursor_to_end = true;
                }
                self.selected = 0;
                self.status = "正在听…".into();
            }
            Err(e) => self.status = e,
        }
    }

    // ───────────────────────── 设置窗口 ─────────────────────────

    fn open_settings(&mut self, tab: Tab) {
        self.open_settings_with(tab, None);
    }

    /// `focus` = 打开「别名与置顶」并选中这一项：(id, 名称)
    fn open_settings_with(&mut self, tab: Tab, focus: Option<(String, String)>) {
        if self.dictation.is_active() {
            self.dictation.cancel();
        }
        self.reload_snippets();
        let targets = self.settings_targets();
        self.settings = Some(SettingsUi::new(&self.cfg, &self.snippets.list, tab, targets, focus));
        self.resize_window(settings::SETTINGS_W, settings::SETTINGS_H);
        // 设置窗口不置顶，方便切到浏览器复制 API Key
        self.ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn close_settings(&mut self) {
        self.settings = None;
        if self.hotkeys_paused {
            self.resume_hotkeys();
        }
        self.resize_window(self.cfg.width, self.cfg.height);
        self.ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        self.was_focused = false;
        self.query.clear();
        self.last_query.clear();
        self.selected = 0;
        self.cursor_to_end = true;
        self.refresh();
    }

    /// 修改窗口大小并水平居中
    fn resize_window(&self, w: f32, h: f32) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(w, h)));
        if let Some(m) = self.ctx.input(|i| i.viewport().monitor_size) {
            let x = ((m.x - w) / 2.0).max(0.0);
            let y = ((m.y - h) / 3.0).max(0.0);
            self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
        }
    }

    fn pause_hotkeys(&mut self) {
        if let Some(m) = &self.hotkey_manager {
            unregister_hotkeys(m, &mut self.hotkeys);
        }
        self.hotkeys_paused = true;
    }

    fn resume_hotkeys(&mut self) -> Option<String> {
        self.hotkeys_paused = false;
        let m = self.hotkey_manager.as_ref()?;
        unregister_hotkeys(m, &mut self.hotkeys);
        let custom_keys = custom_hotkey_actions(&self.cfg, &self.snippets.list, &self.scripts.list, &self.scripts.runner());
        let (list, err) = register_hotkeys(m, &self.cfg, &custom_keys, self.shared.clone());
        self.hotkeys = list;
        err
    }

    fn update_settings(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.settings.take() else { return };

        // 录制快捷键时暂停全局快捷键，避免按下的组合直接触发
        let rec = s.is_recording();
        if rec && !self.hotkeys_paused {
            self.pause_hotkeys();
        } else if !rec && self.hotkeys_paused {
            let _ = self.resume_hotkeys();
        }

        let st = self.file_index.status();
        s.index_status = st.text();
        s.index_network = st.network_lines();
        s.script_list = self
            .scripts
            .list
            .iter()
            .map(|x| (x.title.clone(), x.mode.label().to_string(), x.path.display().to_string()))
            .collect();
        s.script_warnings = self.scripts.warnings.clone();
        let outcome = s.show(ctx);
        for req in s.take_requests() {
            match req {
                SettingsRequest::Rescan => self.start_scan(),
                SettingsRequest::RebuildIndex => self.file_index.rebuild(),
                SettingsRequest::ReloadScripts => {
                    self.scripts.rescan();
                    self.rebuild_script_cands();
                }
                SettingsRequest::NewScript(title, mode) => {
                    let dir = self.scripts.dirs().first().cloned().unwrap_or_else(scripts::default_dir);
                    let mode = ScriptMode::parse(&mode).unwrap_or(ScriptMode::Silent);
                    match scripts::create_script(&dir, &title, mode) {
                        Ok(path) => {
                            platform::exec("open", &["-t".to_string(), path.display().to_string()]);
                            self.scripts.rescan();
                            self.rebuild_script_cands();
                            s.set_message(format!("已新建 {}，改完保存后在 RayCN 里搜「{}」", path.display(), title.trim()), false);
                        }
                        Err(e) => s.set_message(e, true),
                    }
                }
                SettingsRequest::ClearClipboard => {
                    if let Some(c) = &self.clip {
                        c.clear();
                    }
                }
            }
        }

        match outcome {
            SettingsOutcome::None => self.settings = Some(s),
            SettingsOutcome::Close => self.close_settings(),
            SettingsOutcome::Save | SettingsOutcome::SaveClose => {
                let close = matches!(outcome, SettingsOutcome::SaveClose);
                if let Err(e) = s.validate() {
                    s.set_message(e, true);
                    self.settings = Some(s);
                    return;
                }
                let new_snippets = s.snippets_changed().then(|| s.snippet_list());
                match self.apply_settings(s.draft.clone(), new_snippets) {
                    Ok(warning) => {
                        s.mark_saved(warning);
                        if close {
                            self.close_settings();
                        } else {
                            self.settings = Some(s);
                        }
                    }
                    Err(e) => {
                        s.set_message(e, true);
                        self.settings = Some(s);
                    }
                }
            }
        }
    }

    /// 保存设置并立即生效，返回需要提示的警告
    fn apply_settings(&mut self, new: Config, new_snippets: Option<Vec<Snippet>>) -> Result<Option<String>, String> {
        new.save()?;
        let snippets_changed = new_snippets.is_some();
        if let Some(list) = new_snippets {
            self.snippets.replace(list)?;
        }
        let old = std::mem::replace(&mut self.cfg, new);
        let mut warn: Option<String> = None;

        // 脚本命令（和「运行命令」用同一个 shell 设置）
        let shell_changed = old.shell != self.cfg.shell
            || old.shell_args != self.cfg.shell_args
            || old.shell_timeout_secs != self.cfg.shell_timeout_secs;
        if old.script_dirs != self.cfg.script_dirs || shell_changed {
            self.scripts.configure(
                scripts::resolve_dirs(&self.cfg.script_dirs),
                ScriptRunner::new(&self.cfg.shell, &self.cfg.shell_args, self.cfg.shell_timeout_secs),
            );
            self.script_runner = ShellRunner::new(&self.cfg.shell, &self.cfg.shell_args, self.cfg.shell_timeout_secs);
            self.script_runner_seen = 0;
            self.script_output = None;
        }
        self.rebuild_script_cands();

        // 文本片段
        snippets::set_restore_clipboard(self.cfg.snippet_restore_clipboard);
        self.rebuild_snippet_cands();
        if self.cfg.snippet_auto_expand {
            keytap::set_keywords(self.snippets.keywords());
            keytap::start();
        } else {
            keytap::set_keywords(Vec::new());
        }

        // 全局快捷键
        let hotkeys_changed = old.hotkey != self.cfg.hotkey
            || old.ai_hotkey != self.cfg.ai_hotkey
            || old.translate_hotkey != self.cfg.translate_hotkey
            || old.dictation_hotkey != self.cfg.dictation_hotkey
            || old.ocr_hotkey != self.cfg.ocr_hotkey
            || old.ocr_translate_hotkey != self.cfg.ocr_translate_hotkey
            || old.window_hotkeys != self.cfg.window_hotkeys
            || old.item_custom != self.cfg.item_custom
            || old.quicklinks != self.cfg.quicklinks
            || old.script_dirs != self.cfg.script_dirs
            || shell_changed
            || snippets_changed;
        self.rebuild_quicklink_cands();
        self.rebuild_prefs();
        if hotkeys_changed || self.hotkeys_paused {
            warn = self.resume_hotkeys();
        }
        self.hotkey_label = self.cfg.hotkey.clone();

        // 菜单栏图标（菜单里显示了快捷键，所以快捷键变了也要重建）
        if old.tray_icon != self.cfg.tray_icon || old.hotkey != self.cfg.hotkey {
            self.tray = None;
            if self.cfg.tray_icon {
                match tray::create(self.shared.clone(), &self.cfg.hotkey) {
                    Ok(t) => self.tray = Some(t),
                    Err(e) => {
                        warn.get_or_insert(format!("菜单栏图标创建失败：{e}"));
                    }
                }
            }
        }

        // 剪贴板历史
        if old.clipboard_history != self.cfg.clipboard_history
            || old.clipboard_max != self.cfg.clipboard_max
            || old.clipboard_images != self.cfg.clipboard_images
            || old.clipboard_files != self.cfg.clipboard_files
        {
            if let Some(c) = self.clip.take() {
                c.stop();
            }
            if self.cfg.clipboard_history {
                self.clip = Some(ClipHistory::start(clip_options(&self.cfg)));
            }
        }

        // 换算
        self.converter.set_options(&self.cfg.currency_default, &self.cfg.ai_proxy);

        // 运行命令
        if old.shell != self.cfg.shell || old.shell_args != self.cfg.shell_args || old.shell_timeout_secs != self.cfg.shell_timeout_secs {
            self.shell = ShellRunner::new(&self.cfg.shell, &self.cfg.shell_args, self.cfg.shell_timeout_secs);
            self.shell_version_seen = 0;
        }

        if old.kb_paths != self.cfg.kb_paths || old.kb_exclude != self.cfg.kb_exclude {
            kb::prewarm(&KbSettings::from_config(&self.cfg));
        }

        // 文件索引 / 文件搜索
        if old.file_index != self.cfg.file_index
            || old.file_roots != self.cfg.file_roots
            || old.file_exclude != self.cfg.file_exclude
            || index_options(&old) != index_options(&self.cfg)
        {
            if self.cfg.file_index {
                self.file_index.start(file_roots(&self.cfg), &self.cfg.file_exclude, index_options(&self.cfg), &self.ctx);
            } else {
                self.file_index.stop();
            }
        }
        if old.file_roots != self.cfg.file_roots || old.file_fallback_scan != self.cfg.file_fallback_scan || old.file_index != self.cfg.file_index {
            self.files = FileSearcher::new(file_roots(&self.cfg), self.cfg.file_fallback_scan, self.file_index.clone());
            self.quick_files = FileSearcher::new(file_roots(&self.cfg), false, self.file_index.clone());
            self.file_gen_seen = 0;
            self.quick_gen_seen = 0;
        }
        if old.file_sort != self.cfg.file_sort {
            self.file_sort = FileSort::from_config(&self.cfg.file_sort);
        }

        // AI：默认模型改了就切到新的默认模型，否则保持当前选中的
        let current = old.ai_providers.get(self.ai_provider).map(|p| p.name.clone());
        let by_name = |name: &str| self.cfg.ai_providers.iter().position(|p| p.name == name);
        self.ai_provider = if old.ai_default != self.cfg.ai_default {
            by_name(&self.cfg.ai_default)
        } else {
            current.as_deref().and_then(by_name).or_else(|| by_name(&self.cfg.ai_default))
        }
        .unwrap_or(0);
        self.rebuild_ai_cmd_cands();

        // 字体
        if old.font_path != self.cfg.font_path && fonts::install(&self.ctx, self.cfg.font_path.as_deref()).is_none() {
            warn.get_or_insert("找不到这个字体文件，继续使用原来的字体".to_string());
        }

        // 应用图标
        if self.cfg.show_icons && !old.show_icons {
            let paths: Vec<PathBuf> = self
                .candidates
                .iter()
                .filter(|c| c.item.kind == Kind::App)
                .filter_map(|c| c.item.icon.clone())
                .collect();
            self.icons.load(paths, &self.ctx);
        }

        self.error = warn.clone();
        self.status = format!("已索引 {} 个应用 · 唤起快捷键 {}", self.app_count, self.hotkey_label);
        self.refresh();
        Ok(warn)
    }

    /// 片段文件被修改后重新加载，并更新自动展开的关键词
    fn reload_snippets(&mut self) {
        if self.snippets.reload_if_changed() {
            self.after_snippets_changed();
        }
    }

    fn after_snippets_changed(&mut self) {
        self.rebuild_snippet_cands();
        if self.cfg.snippet_auto_expand {
            keytap::set_keywords(self.snippets.keywords());
        }
    }

    fn poll_background(&mut self) {
        let ctx = self.ctx.clone();
        self.icons.poll(&ctx);

        if self.shared.rescan.swap(false, Ordering::SeqCst) {
            self.start_scan();
            self.status = "正在重新扫描应用…".into();
        }

        let received = self.apps_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(apps) = received {
            self.apps_rx = None;
            self.rebuild_candidates(apps);
            self.status = format!("已索引 {} 个应用 · 唤起快捷键 {}", self.app_count, self.hotkey_label);
            self.refresh();
        }

        // AI / 翻译 / 听写 有新内容时刷新列表
        let cv = self.chat.version();
        if cv != self.chat_version_seen {
            self.chat_version_seen = cv;
            if ai_query(self.query.trim_start()).is_some() {
                self.refresh_keep();
            }
        }
        let kv = self.kb_search.version();
        if kv != self.kb_version_seen {
            self.kb_version_seen = kv;
            if kb_search_query(self.query.trim_start()).is_some() {
                self.refresh_keep();
            }
        }
        let tv = self.trans.version();
        if tv != self.trans_version_seen {
            self.trans_version_seen = tv;
            if translate_query(self.query.trim_start()).is_some() || self.showing_ocr() {
                self.refresh_keep();
            }
        }
        let ov = self.ocr_runner.version();
        if ov != self.ocr_version_seen {
            self.ocr_version_seen = ov;
            self.finish_ocr();
        }
        let dv = self.dictation.version();
        if dv != self.dict_version_seen {
            self.dict_version_seen = dv;
            if dictation_query(self.query.trim_start()) {
                self.refresh_keep();
            }
        }
        // 停止输入一会儿后自动翻译
        if let Some((key, text, target, since)) = self.trans_pending.clone() {
            let still = translate_query(self.query.trim_start())
                .map(|t| {
                    let (tg, tx) = parse_translate(t, &self.cfg.translate_to_native, &self.cfg.translate_to_foreign);
                    trans_key(&tg, tx) == key
                })
                .unwrap_or(false);
            if !still {
                self.trans_pending = None;
            } else if since.elapsed() >= TRANSLATE_DELAY {
                self.start_translate(&text, &target);
                self.refresh_keep();
            } else {
                self.ctx
                    .request_repaint_after(TRANSLATE_DELAY.saturating_sub(since.elapsed()) + Duration::from_millis(20));
            }
        }

        // 命令有新输出时刷新列表（保持当前选中项）
        let sv = self.shell.version();
        if sv != self.shell_version_seen {
            self.shell_version_seen = sv;
            if shell_query(self.query.trim_start()).is_some() {
                let sel = self.selected;
                self.refresh();
                self.selected = sel.min(self.items.len().saturating_sub(1));
            }
        }

        let cv = self.converter.version();
        if cv != self.conv_version_seen {
            self.conv_version_seen = cv;
            self.refresh_keep();
        }
        if let Some(t) = self.refresh_at {
            if Instant::now() >= t {
                self.refresh_at = None;
                self.refresh_keep();
            } else {
                self.ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
            }
        }

        // 脚本：后台运行完成 / 内联结果更新 / 输出更新
        let sv = self.scripts.version();
        if sv != self.scripts_version_seen {
            self.scripts_version_seen = sv;
            for r in self.scripts.take_results() {
                self.status = if r.ok { format!("{}：{}", r.title, r.message) } else { format!("{} 失败：{}", r.title, r.message) };
            }
            self.refresh_keep();
        }
        let rv = self.script_runner.version();
        if rv != self.script_runner_seen {
            self.script_runner_seen = rv;
            if self.script_output.is_some() {
                self.refresh_keep();
            }
        }

        // 索引加载 / 扫描完成：正在显示的文件结果重新搜索一次
        let iv = self.file_index.version();
        if iv != self.index_version_seen {
            self.index_version_seen = iv;
            self.files.invalidate();
            self.quick_files.invalidate();
            if !self.query.trim().is_empty() {
                self.refresh_keep();
            }
        }

        let g = self.files.version();
        if g != self.file_gen_seen {
            self.file_gen_seen = g;
            let sel = self.selected;
            self.refresh();
            self.selected = sel.min(self.items.len().saturating_sub(1));
        }
        let qg = self.quick_files.version();
        if qg != self.quick_gen_seen {
            self.quick_gen_seen = qg;
            self.refresh_keep();
        }
        // lazydrive 历史版本读完了
        if crate::cloud::take_versions_dirty() && self.query.starts_with(crate::cloud::VERSIONS_PREFIX) {
            self.refresh_keep();
        }
    }

    // ───────────────────────── 搜索 ─────────────────────────

    fn set_items(&mut self, items: Vec<Item>) {
        // 用到的 Emoji 图标（Emoji 搜索、脚本图标）在后台画出来
        let emojis: Vec<String> = items
            .iter()
            .filter_map(|it| it.icon.as_ref())
            .filter(|p| is_emoji_key(p))
            .map(|p| p.to_string_lossy().trim_start_matches("emoji://").to_string())
            .take(200)
            .collect();
        if !emojis.is_empty() {
            let ctx = self.ctx.clone();
            self.icons.load_emojis(emojis, &ctx);
        }
        self.items = items;
        if self.selected >= self.items.len() {
            self.selected = 0;
        }
    }

    fn refresh(&mut self) {
        self.file_status = None;

        // 脚本参数输入
        if self.arg_mode.is_some() {
            self.sync_arg_value();
            let items = self.script_arg_items();
            self.set_items(items);
            self.file_status = Some(self.script_arg_status());
            return;
        }

        let raw = self.query.trim_start().to_string();
        let q = raw.trim().to_string();

        // 脚本输出
        if self.script_output.is_some() && q.is_empty() {
            let items = self.script_output_items();
            self.set_items(items);
            return;
        }

        // 文字识别结果
        if self.ocr.is_some() && q.is_empty() {
            let items = self.ocr_items();
            self.set_items(items);
            return;
        }

        if q.is_empty() {
            let mut items = self.home_items();
            self.fill_inline(&mut items);
            self.load_file_thumbs(&items);
            self.set_items(items);
            return;
        }

        // 运行命令：> 命令 / $ 命令
        if let Some(cmd) = shell_query(&raw) {
            let cmd = cmd.to_string();
            let items = self.shell_items(&cmd);
            self.set_items(items);
            self.file_status = Some(format!(
                "{} · 工作目录 ~ · 超时 {} 秒 · Cmd+回车 在{}中运行 · Tab 填入历史",
                self.shell.shell_name(),
                self.shell.timeout_secs(),
                terminal_name(&self.cfg.terminal)
            ));
            return;
        }

        // 知识库检索：kbs 关键词（只列出资料，不问 AI）
        if let Some(kq) = kb_search_query(&raw) {
            let kq = kq.to_string();
            let items = self.kb_search_items(&kq);
            self.set_items(items);
            return;
        }

        // AI 对话：ai 问题 / ? 问题；引用知识库：kb 问题
        if let Some(aq) = ai_query(&raw) {
            let aq = aq.to_string();
            let items = self.ai_items(&aq, is_kb_query(&raw));
            self.set_items(items);
            self.file_status = Some(format!(
                "{} · Tab 切换模型（{}/{}） · 连续对话最多带 {} 轮",
                self.provider_label_for(""),
                (self.ai_provider + 1).min(self.cfg.ai_providers.len()),
                self.cfg.ai_providers.len(),
                self.cfg.ai_history_turns
            ));
            return;
        }

        // 翻译：fy 文字 / fy en 文字
        if let Some(tq) = translate_query(&raw) {
            let tq = tq.to_string();
            let (target, text) = parse_translate(&tq, &self.cfg.translate_to_native, &self.cfg.translate_to_foreign);
            let text = text.to_string();
            let items = self.translate_items(&text, &target);
            if self.cfg.translate_live && !text.is_empty() {
                let key = trans_key(&target, &text);
                let done = self.trans.last().map(|t| t.question == key).unwrap_or(false);
                let waiting = self.trans_pending.as_ref().map(|(k, ..)| *k == key).unwrap_or(false);
                if !done && !waiting {
                    self.trans_pending = Some((key, text.clone(), target.clone(), Instant::now()));
                    self.ctx.request_repaint_after(TRANSLATE_DELAY + Duration::from_millis(20));
                }
            }
            self.set_items(items);
            self.file_status = Some(format!(
                "{} · 中文→{}，其他→{} · fy en / ja / ko … 指定语言",
                self.provider_label_for(&self.cfg.translate_provider),
                self.cfg.translate_to_foreign,
                self.cfg.translate_to_native
            ));
            return;
        }

        // 听写：dt
        if dictation_query(&raw) {
            let items = self.dictation_items();
            self.set_items(items);
            self.file_status = Some(format!(
                "macOS 语音识别 · {} · {}",
                self.cfg.dictation_locale,
                if self.cfg.dictation_on_device_only { "仅本地识别，不联网" } else { "优先本地识别" }
            ));
            return;
        }

        // 文本片段：sn 关键词
        if let Some(sq) = snippet_query(&raw) {
            let sq = sq.to_string();
            self.reload_snippets();
            let items = self.snippet_items(&sq);
            self.set_items(items);
            self.file_status = Some(self.snippet_status());
            return;
        }

        // 剪贴板历史：cb 关键词
        if let Some(cq) = clip_query(&raw) {
            let items = self.clip_items(cq);
            // 图片记录显示缩略图
            let thumbs: Vec<PathBuf> = items
                .iter()
                .filter(|it| it.kind == Kind::Clip)
                .filter_map(|it| it.icon.clone())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("png"))
                .collect();
            self.icons.load_images(thumbs, &self.ctx);
            self.set_items(items);
            self.file_status = Some(self.clip_status());
            return;
        }

        // Emoji：em 关键词
        if let Some(eq) = emoji_query(&raw) {
            let eq = eq.to_string();
            let items = self.emoji_items(&eq);
            self.set_items(items);
            self.file_status = Some("回车插入到前一个应用 · Cmd+回车 仅复制 · 支持中文、拼音、英文".into());
            return;
        }

        // 退出应用：quit 关键词
        if let Some(kq) = quit_query(&raw) {
            let kq = kq.to_string();
            let items = self.quit_items(&kq);
            self.set_items(items);
            self.file_status = Some("回车退出 · Cmd+回车 强制退出（未保存的内容会丢失）".into());
            return;
        }

        // lazydrive 网盘：某个文件的历史版本（lzv 相对路径）
        if let Some(rel) = raw.strip_prefix(crate::cloud::VERSIONS_PREFIX) {
            let items = cloud_version_items(rel.trim(), &self.ctx);
            self.set_items(items);
            self.file_status = Some("回车恢复（当前内容会先存成一个历史版本）· Cmd+回车 恢复成副本".into());
            return;
        }

        // 文件搜索：f 关键词（文件名） / fc 关键词（文件内容）
        if let Some((mode, fq)) = file_query(&raw) {
            let fq = fq.to_string();
            let fquery = FileQuery::parse(&fq);
            let mut items = Vec::new();
            let index_note = self.index_note();
            if fquery.is_empty() {
                let (t, s) = match mode {
                    FileMode::Content => ("输入要搜索的内容，例如：fc 报销 发票", "在文件内容和元数据中全文搜索（Spotlight）".to_string()),
                    _ => (
                        "输入文件名，例如：f 简历 · f jl · f 报告 .pdf · f #图片 · f 项目 方案",
                        format!("支持拼音首字母、扩展名、#图片 #文档 #视频 #音频 #压缩包 #代码 #文件夹 · {index_note}"),
                    ),
                };
                items.push(hint(t, &s, Action::Nothing));
            } else {
                self.files.search(&fq, mode, &self.ctx);
                match self.files.results_for(&fq, mode) {
                    None => items.push(hint("正在搜索…", &index_note, Action::Nothing)),
                    Some(snap) => {
                        let total = snap.hits.len();
                        let max = self.cfg.file_max_results.max(1);
                        let mut hits = snap.hits;
                        files::sort_hits(&mut hits, self.file_sort, &fq);
                        let now = clipboard::now();
                        let thumbs = self.cfg.file_thumbnails;
                        items.extend(hits.into_iter().take(max).map(|h| file_item(h, now, thumbs)));

                        if !snap.done {
                            items.push(hint("正在补充搜索…", "找到的文件会自动加入列表", Action::Nothing));
                        } else if total == 0 {
                            let (title, tip, next) = if fquery.words.is_empty() && !self.file_index.is_ready() {
                                (
                                    "只按类型筛选需要用到文件索引".to_string(),
                                    format!("{index_note}；也可以加上文件名关键词"),
                                    Action::Nothing,
                                )
                            } else {
                                match mode {
                                    FileMode::Content => ("没有找到匹配的文件".to_string(), "换个关键词试试".to_string(), Action::Nothing),
                                    _ => (
                                        "没有找到匹配的文件".to_string(),
                                        format!("换个关键词，或试试全文搜索：fc {}", fquery.words.join(" ")),
                                        Action::SetQuery(format!("fc {}", fquery.words.join(" "))),
                                    ),
                                }
                            };
                            items.push(hint(&title, &tip, next));
                        }

                        let plus = if snap.truncated || snap.walk_partial { "+" } else { "" };
                        let shown = if total > max { format!("（显示前 {max} 个）") } else { String::new() };
                        let filter = fquery.filter_label();
                        let filter = if filter.is_empty() { String::new() } else { format!(" · 筛选 {filter}") };
                        self.file_status = Some(format!(
                            "{total}{plus} 个{filter}{shown} · {} · Tab 切换",
                            self.file_sort.label()
                        ));
                    }
                }
            }
            self.load_file_thumbs(&items);
            self.set_items(items);
            return;
        }

        let mut items: Vec<Item> = Vec::new();

        // 前缀网页搜索：bd 天气 / bing 天气 / 360 天气 / gg 天气
        let mut web_q = q.clone();
        let mut prefix_engine: Option<&str> = None;
        if let Some((engine, rest)) = web::parse_prefix(&q) {
            if !rest.is_empty() {
                items.push(web::search_item(engine, rest));
                web_q = rest.to_string();
                prefix_engine = Some(engine.key);
            }
        }

        // 快捷链接：关键词 空格 内容（tb 机械键盘）
        if let Some((i, arg)) = self.quicklink_prefix(&q) {
            let l = &self.cfg.quicklinks[i];
            items.push(
                Item::new(l.id(), format!("{}：{arg}", l.name), format!("回车打开 · {}", l.link.trim()), Kind::Link, Action::OpenQuicklink(i, arg.clone()))
                    .with_badge("链"),
            );
            web_q = arg;
        } else if raw.ends_with(' ') {
            // 刚输入「关键词 空格」：提示输入内容
            let ql = q.to_lowercase();
            if let Some(l) = self.cfg.quicklinks.iter().find(|l| l.needs_query() && l.prefix().to_lowercase() == ql) {
                items.push(hint(&format!("{}：输入要搜索的内容", l.name), l.link.trim(), Action::Nothing));
            }
        }

        // 计算器
        if let Some(v) = calc::eval_if_expr(&q) {
            let s = calc::format_num(v);
            items.push(
                Item::new("calc", format!("= {s}"), format!("{q}    回车复制结果"), Kind::Calc, Action::Copy(s))
                    .with_badge("="),
            );
        }

        // 换算：单位、汇率、时区、日期、进制、百分比
        for (i, c) in self.converter.convert(&q, &self.ctx).into_iter().enumerate() {
            let action = if c.copy.is_empty() { Action::Nothing } else { Action::Copy(c.copy) };
            items.push(Item::new(format!("conv:{i}"), c.title, c.subtitle, Kind::Calc, action).with_badge(c.kind.badge()));
        }

        // 音量 50
        if let Some(v) = volume_query(&q) {
            items.push(
                Item::new("vol:set", format!("把音量设为 {v}%"), "回车执行", Kind::Command, Action::Osascript(format!("set volume output volume {v}")))
                    .with_badge("音"),
            );
        }

        // 网址
        if web::looks_like_url(&q) {
            let url = web::normalize_url(&q);
            items.push(
                Item::new("url", format!("打开 {url}"), "在默认浏览器中打开", Kind::Web, Action::OpenUrl(url))
                    .with_badge("网"),
            );
        }

        // 应用 + 命令
        // 应用 + 命令 + 片段 + AI 命令 + 快捷链接；别名完全匹配排第一，置顶的更靠前
        let ql = q.to_lowercase();
        let mut scored: Vec<(i64, &Candidate)> = self
            .all_cands()
            .filter_map(|c| {
                let pref = self.prefs.get(&c.item.id);
                let by_alias = pref.and_then(|p| custom::alias_score(&p.alias, &ql));
                let base = match (self.matcher.score(&c.keys, &q), by_alias) {
                    (None, None) => return None,
                    (a, b) => a.unwrap_or(i64::MIN / 4).max(b.unwrap_or(i64::MIN / 4)),
                };
                let usage = (self.usage.get(&c.item.id).min(10) as i64) * 25;
                let pin = if pref.is_some_and(|p| p.pinned) { 300 } else { 0 };
                Some((base + usage + pin, c))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored.truncate(self.cfg.max_results);
        let found: Vec<Item> = scored.into_iter().map(|(_, c)| self.decorate(c.item.clone())).collect();
        items.extend(found);

        // 主搜索里顺带显示文件
        if self.cfg.file_in_main_search && self.cfg.file_main_max > 0 && q.chars().count() >= 2 {
            self.quick_files.search(&q, FileMode::Quick, &self.ctx);
            if let Some(snap) = self.quick_files.results_for(&q, FileMode::Quick) {
                let top = file_index::top_hits(snap.hits, self.cfg.file_main_max);
                if !top.is_empty() {
                    let now = clipboard::now();
                    let thumbs = self.cfg.file_thumbnails;
                    let mut header = Item::new("hint:files-header", "", "", Kind::Hint, Action::SetQuery(format!("f {q}"))).as_compact();
                    header.title = "—— 文件（回车查看全部）——".into();
                    items.push(header);
                    items.extend(top.into_iter().map(|h| file_item(h, now, thumbs)));
                }
            }
        }

        // 兜底：搜索文件 / 网页
        items.push(
            Item::new("hint:file", format!("搜索文件名 “{q}”"), "文件索引 + Spotlight，按修改时间排序，支持拼音", Kind::File, Action::SetQuery(format!("f {q}")))
                .with_badge("找"),
        );
        items.push(
            Item::new("hint:fc", format!("搜索文件内容 “{q}”"), "在文档内容中全文搜索", Kind::File, Action::SetQuery(format!("fc {q}")))
                .with_badge("文"),
        );
        items.push(
            Item::new("hint:shell", format!("作为命令运行 “{q}”"), "填入 > 前缀，回车后在这里显示输出", Kind::Shell, Action::SetQuery(format!("> {q}")))
                .with_badge(">_"),
        );
        // 兜底搜索引擎（输入了前缀时，用去掉前缀后的关键词，并跳过已经排在第一的那个引擎）
        let mut used: Vec<&str> = prefix_engine.into_iter().collect();
        for key in &self.cfg.default_engines {
            if let Some(engine) = web::find(key) {
                if !used.contains(&engine.key) {
                    used.push(engine.key);
                    items.push(web::search_item(engine, &web_q));
                }
            }
        }

        self.fill_inline(&mut items);
        self.load_file_thumbs(&items);
        self.set_items(items);
    }

    /// 给列表里的文件加载缩略图（只加载前面能看到的几十个）
    fn load_file_thumbs(&mut self, items: &[Item]) {
        if !self.cfg.file_thumbnails {
            return;
        }
        let paths: Vec<PathBuf> = items
            .iter()
            .filter(|it| it.kind == Kind::File)
            .filter_map(|it| it.icon.clone())
            .take(40)
            .collect();
        if !paths.is_empty() {
            let ctx = self.ctx.clone();
            self.icons.load_thumbs(paths, &ctx);
        }
    }

    /// 文件索引的状态（用于提示）
    fn index_note(&self) -> String {
        let st = self.file_index.status();
        if !st.enabled {
            "文件索引已关闭，只用 Spotlight".into()
        } else if !st.ready {
            format!("文件索引建立中（已扫描 {} 个），暂时用 Spotlight", st.scanned)
        } else {
            st.text()
        }
    }

    fn clip_items(&self, filter: &str) -> Vec<Item> {
        let Some(clip) = &self.clip else {
            return vec![hint("剪贴板历史已关闭", "回车打开设置，在「剪贴板」页里打开", Action::OpenSettings(Tab::Clipboard))];
        };
        // cb 图片 / cb 文件 / cb 文本：只看某一类
        let (only, f) = match filter.trim() {
            "图片" | "图" | "image" | "img" => (Some(ClipKind::Image), String::new()),
            "文件" | "file" | "files" => (Some(ClipKind::Files), String::new()),
            "文本" | "文字" | "text" => (Some(ClipKind::Text), String::new()),
            other => (None, other.to_lowercase()),
        };
        let now = clipboard::now();
        let action_hint = if self.cfg.clipboard_paste { "回车粘贴 · Cmd+回车 仅复制" } else { "回车复制" };

        let mut items: Vec<Item> = clip
            .snapshot()
            .into_iter()
            .filter(|e| only.map_or(true, |k| e.kind == k))
            .filter(|e| f.is_empty() || e.search_text().to_lowercase().contains(&f))
            .take(100)
            .enumerate()
            .map(|(i, e)| {
                let (badge, info) = match e.kind {
                    ClipKind::Text => ("贴", format!("{} 字", e.text.chars().count())),
                    ClipKind::Image => ("图", "图片".to_string()),
                    ClipKind::Files => {
                        let first = e.files.first().map(|f| pretty_path(Path::new(f))).unwrap_or_default();
                        let info = if e.files.len() == 1 { first } else { format!("{} 个文件 · {first} …", e.files.len()) };
                        ("件", info)
                    }
                };
                let sub = format!("{} · {} · {}", clipboard::ago(now, e.time), info, action_hint);
                let icon = match e.kind {
                    ClipKind::Image => e.image_path(),
                    ClipKind::Files if e.files.len() == 1 && e.files[0].ends_with(".app") => Some(PathBuf::from(&e.files[0])),
                    _ => None,
                };
                let mut item = Item::new(format!("clip:{i}"), e.title(), sub, Kind::Clip, Action::PasteClip(e)).with_badge(badge);
                item.icon = icon;
                item
            })
            .collect();

        if items.is_empty() {
            let msg = if f.is_empty() && only.is_none() { "剪贴板历史为空" } else { "没有匹配的剪贴板记录" };
            items.push(hint(msg, "复制一些文字、图片或文件后再来看看", Action::Nothing));
        } else if f.is_empty() && only.is_none() {
            items.push(
                Item::new("clip:clear", "清空剪贴板历史", "删除所有记录（包括保存的图片）", Kind::Command, Action::ClearClipboard)
                    .with_badge("清")
                    .dangerous(),
            );
        }
        items
    }

    fn clip_status(&self) -> String {
        let Some(clip) = &self.clip else { return "剪贴板历史已关闭".into() };
        let list = clip.snapshot();
        let images = list.iter().filter(|e| e.kind == ClipKind::Image).count();
        let files = list.iter().filter(|e| e.kind == ClipKind::Files).count();
        format!(
            "{} 条记录（图片 {images}，文件 {files}） · cb 图片 / cb 文件 只看一类 · Cmd+Delete 删除选中的记录",
            list.len()
        )
    }

    fn emoji_items(&self, q: &str) -> Vec<Item> {
        let all = emoji::all();
        let make = |e: &emoji::Emoji| {
            // Emoji 本身用系统彩色字体画成图标显示（界面字体里的 Emoji 是黑白的，很多会显示成方框）
            let mut item = Item::new(format!("emoji:{}", e.ch), e.name.to_string(), e.describe(), Kind::Emoji, Action::Paste(e.ch.to_string()))
                .with_badge("");
            item.icon = Some(emoji_key(e.ch));
            item
        };
        let q = q.trim();
        if q.is_empty() {
            // 常用的在前，然后按默认顺序
            let mut used: Vec<(u32, usize)> = all
                .iter()
                .enumerate()
                .map(|(i, e)| (self.usage.get(&format!("emoji:{}", e.ch)), i))
                .filter(|(n, _)| *n > 0)
                .collect();
            used.sort_by(|a, b| b.0.cmp(&a.0));
            let mut seen: Vec<usize> = used.iter().map(|(_, i)| *i).take(24).collect();
            for i in 0..all.len() {
                if seen.len() >= 120 {
                    break;
                }
                if !seen.contains(&i) {
                    seen.push(i);
                }
            }
            return seen.into_iter().map(|i| make(&all[i])).collect();
        }
        let mut hits = emoji::search(q, &self.matcher);
        for h in hits.iter_mut() {
            let bonus = self.usage.get(&format!("emoji:{}", all[h.0].ch)).min(10) as i64 * 25;
            h.1 += bonus;
        }
        hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut items: Vec<Item> = hits.into_iter().take(120).map(|(i, _)| make(&all[i])).collect();
        if items.is_empty() {
            items.push(hint("没有找到这个表情", "试试其他关键词，例如 笑、哭、心、猫、火", Action::Nothing));
        }
        items
    }

    fn quit_items(&self, q: &str) -> Vec<Item> {
        let me = own_pid();
        let q = q.trim();
        let mut apps: Vec<(i64, platform::RunningApp)> = platform::running_apps()
            .into_iter()
            .filter(|a| a.pid != me)
            .filter_map(|a| {
                if q.is_empty() {
                    return Some((0, a));
                }
                let stem = a
                    .path
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let keys = build_keys(&[a.name.as_str(), stem.as_str()]);
                self.matcher.score(&keys, q).map(|s| (s, a))
            })
            .collect();
        if q.is_empty() {
            apps.sort_by(|a, b| a.1.name.cmp(&b.1.name));
        } else {
            apps.sort_by(|a, b| b.0.cmp(&a.0));
        }
        let mut items: Vec<Item> = apps
            .into_iter()
            .map(|(_, a)| {
                let sub = a.path.as_deref().map(pretty_path).unwrap_or_default();
                let mut item = Item::new(format!("quit:{}", a.pid), format!("退出 {}", a.name), sub, Kind::Command, Action::QuitApp(a.pid, a.name.clone()))
                    .with_badge("退");
                item.icon = a.path;
                item
            })
            .collect();
        if items.is_empty() {
            items.push(hint("没有匹配的正在运行的应用", "", Action::Nothing));
        }
        if q.is_empty() {
            if let Some(c) = self.candidates.iter().find(|c| c.item.id == "cmd:quit-all") {
                items.push(c.item.clone());
            }
            if let Some(c) = self.candidates.iter().find(|c| c.item.id == "cmd:force-quit") {
                items.push(c.item.clone());
            }
        }
        items
    }

    fn ai_items(&self, q: &str, kb_mode: bool) -> Vec<Item> {
        let turns = self.chat.turns();
        let label = self.provider_label_for("");
        let mut items = Vec::new();
        if let Err(e) = self.ask_options("", String::new()) {
            items.push(hint(&e, "回车打开设置里的「AI 模型」页面 · Tab 切换到其他模型", Action::OpenSettings(Tab::Ai)));
        }
        let kb_ready = KbSettings::from_config(&self.cfg).is_configured();
        if kb_mode && !kb_ready {
            items.push(hint(
                "还没有设置知识库目录",
                "回车打开设置里的「知识库」页面，添加 Obsidian 库或 Markdown 文件夹",
                Action::OpenSettings(Tab::Knowledge),
            ));
        }
        // 默认是否引用知识库
        let use_kb = kb_ready && (kb_mode || self.cfg.kb_in_ai);

        if q.is_empty() {
            if turns.is_empty() {
                if kb_mode {
                    items.push(hint(
                        "输入问题，例如：kb 青藤 HIDS 怎么部署",
                        &format!("先检索本地知识库，再让 {label} 根据资料回答 · kbs 关键词 只搜索资料"),
                        Action::Nothing,
                    ));
                } else {
                    items.push(hint(
                        "输入问题，例如：ai 用 Rust 读取 JSON 文件",
                        &format!("{label} · Tab 切换模型 · 也可以直接用 ? 开头提问 · kb 问题 引用本地知识库"),
                        Action::Nothing,
                    ));
                }
            } else {
                items.extend(self.ai_conversation_items(&turns));
            }
            items.extend(self.ai_cmd_cands.iter().map(|c| c.item.clone()));
            return items;
        }

        let asked = turns.last().map(|t| t.question == q).unwrap_or(false);
        if !asked {
            let ctx_n = turns
                .iter()
                .filter(|t| matches!(t.phase, AiPhase::Done | AiPhase::Stopped) && !t.answer.trim().is_empty())
                .count()
                .min(self.cfg.ai_history_turns);
            let sub = if ctx_n == 0 {
                format!("回车发送 · {label}")
            } else {
                format!("回车发送，带上前 {ctx_n} 轮对话 · {label}")
            };
            let plain = Item::new("ai:ask", format!("问 AI：{q}"), sub.clone(), Kind::Ai, Action::AskAi(q.to_string(), q.to_string(), false))
                .with_badge("问");
            let with_kb = Item::new(
                "ai:ask-kb",
                format!("问知识库：{q}"),
                format!("先检索本地知识库，再根据资料回答 · {sub}"),
                Kind::Ai,
                Action::AskKb(q.to_string(), false),
            )
            .with_badge("库");
            if use_kb {
                items.push(with_kb);
                let mut plain = plain;
                plain.title = format!("不引用知识库，直接问：{q}");
                items.push(plain);
            } else {
                items.push(plain);
                if kb_ready {
                    items.push(with_kb);
                }
            }
            if !turns.is_empty() {
                let action = if use_kb { Action::AskKb(q.to_string(), true) } else { Action::AskAi(q.to_string(), q.to_string(), true) };
                items.push(Item::new("ai:ask-new", format!("在新对话中问：{q}"), "不带之前的上下文", Kind::Ai, action).with_badge("新"));
            }
        }
        items.extend(self.ai_conversation_items(&turns));
        items
    }

    // ───────────────────────── 文字识别 ─────────────────────────

    /// 开始识别一张图片（截图、图片文件、剪贴板里的图片）
    fn start_ocr(&mut self, path: PathBuf, translate: bool, screenshot: bool, no_permission: bool) {
        let ctx = self.ctx.clone();
        let id = self.ocr_runner.start(path.clone(), self.cfg.ocr_languages.clone(), &ctx);
        self.ocr = Some(OcrView {
            id,
            path,
            translate,
            screenshot,
            no_permission,
            result: None,
            started: Instant::now(),
            target: String::new(),
            copied: false,
        });
        self.query.clear();
        self.last_query.clear();
        self.script_output = None;
        self.selected = 0;
        self.status = "正在识别文字…".into();
    }

    fn showing_ocr(&self) -> bool {
        self.ocr.is_some() && self.query.trim().is_empty() && self.script_output.is_none() && self.arg_mode.is_none()
    }

    /// 识别完成：自动复制，需要的话开始翻译
    fn finish_ocr(&mut self) {
        let Some(id) = self.ocr.as_ref().filter(|v| v.result.is_none()).map(|v| v.id) else { return };
        let Some(r) = self.ocr_runner.take(id) else { return };
        let mut job = None;
        if let Some(v) = self.ocr.as_mut() {
            self.status = match &r {
                Ok(res) if res.text.is_empty() => "没有识别到文字".to_string(),
                Ok(res) => format!("识别完成 · {} 行 · {:.1} 秒", res.lines.iter().filter(|l| !l.trim().is_empty()).count(), res.elapsed.as_secs_f32()),
                Err(e) => e.clone(),
            };
            if let Ok(res) = &r {
                if !res.text.is_empty() {
                    v.target = auto_target(&res.text, &self.cfg.translate_to_native, &self.cfg.translate_to_foreign);
                    if self.cfg.ocr_copy && platform::copy_text(&res.text) {
                        v.copied = true;
                    }
                    if v.translate {
                        job = Some((res.text.clone(), v.target.clone()));
                    }
                }
            }
            v.result = Some(r);
        }
        if let Some((text, target)) = job {
            self.start_translate(&text, &target);
        }
        if self.showing_ocr() {
            self.selected = 0;
            self.refresh_keep();
        }
    }

    fn ocr_items(&self) -> Vec<Item> {
        let Some(v) = &self.ocr else { return Vec::new() };
        let mut items = Vec::new();
        let width = self.wrap_width();
        let again = |t: bool| {
            Item::new("ocr:again", if t { "重新截图翻译" } else { "重新截图" }, "框选另一块区域", Kind::Command, Action::Screenshot(t)).with_badge("截")
        };
        let open_img = Item::new(
            "ocr:open",
            if v.screenshot { "打开截图" } else { "打开图片" },
            v.path.display().to_string(),
            Kind::File,
            Action::Open(v.path.clone()),
        )
        .with_badge("图");
        let perm = hint(
            "截到的可能只是桌面背景：RayCN 需要「屏幕录制」权限",
            "回车打开系统设置，允许 RayCN（用 cargo run 运行时是你的终端），然后重新打开 RayCN",
            Action::OpenUrl(ocr::SCREEN_CAPTURE_SETTINGS.into()),
        );

        match &v.result {
            None => items.push(hint("正在识别文字…", "macOS 本地识别，不联网", Action::Nothing)),
            Some(Err(e)) => {
                items.push(
                    Item::new("ocr:err", format!("识别失败：{e}"), "回车重试", Kind::Command, Action::OcrImage(v.path.clone(), v.translate)).with_badge("错"),
                );
                if v.screenshot {
                    items.push(again(v.translate));
                }
                items.push(open_img);
            }
            Some(Ok(r)) if r.text.is_empty() => {
                items.push(hint(
                    "没有识别到文字",
                    "试试框选得大一些、清楚一些；或者在设置里加上对应的识别语言",
                    Action::OpenSettings(Tab::TranslateDictation),
                ));
                if v.no_permission {
                    items.push(perm);
                }
                if v.screenshot {
                    items.push(again(v.translate));
                }
                items.push(open_img);
            }
            Some(Ok(r)) => {
                let n = r.lines.iter().filter(|l| !l.trim().is_empty()).count();
                let copied = if v.copied { " · 已复制到剪贴板" } else { "" };
                let sub = format!("本地识别 · {:.1} 秒{copied} · Cmd+K 更多操作", r.elapsed.as_secs_f32());
                if v.translate {
                    items.extend(self.translate_items(&r.text, &v.target));
                    items.push(Item::new("ocr:header", format!("原文 · {n} 行 · 回车复制"), sub, Kind::Command, Action::Copy(r.text.clone())).with_badge("原"));
                } else {
                    items.push(Item::new("ocr:header", format!("识别到 {n} 行文字 · 回车复制"), sub, Kind::Command, Action::Copy(r.text.clone())).with_badge("识"));
                    items.push(
                        Item::new("ocr:translate", format!("翻译成{}", v.target), "用大模型翻译识别出来的文字", Kind::Translate, Action::OcrTranslate)
                            .with_badge("译"),
                    );
                    items.push(Item::new("ocr:paste", "粘贴到前一个应用", "", Kind::Command, Action::Paste(r.text.clone())).with_badge("贴"));
                    if n > 1 {
                        items.push(
                            Item::new("ocr:merge", "合并成一段并复制", "去掉截图里自动折行产生的换行", Kind::Command, Action::Copy(ocr::merge_paragraphs(&r.lines)))
                                .with_badge("并"),
                        );
                    }
                    items.push(
                        Item::new(
                            "ocr:ai",
                            "让 AI 解释这段文字",
                            "先修正识别错误，再解释意思；报错信息会说明原因和解决办法",
                            Kind::Ai,
                            Action::AskAi(
                                format!("解释截图里的文字：{}", clipboard::one_line(&r.text)),
                                format!(
                                    "下面是从截图里识别出来的文字，可能有个别识别错误。先修正明显的识别错误，再用简体中文解释它的意思；如果是代码或报错信息，说明原因和解决办法。\n\n{}",
                                    r.text
                                ),
                                true,
                            ),
                        )
                        .with_badge("问"),
                    );
                    if v.screenshot {
                        items.push(again(false));
                    }
                    items.push(open_img.clone());
                }
                for (i, line) in r.lines.iter().enumerate() {
                    for (j, part) in ai::wrap(line, width).into_iter().enumerate() {
                        items.push(Item::new(format!("ocr:l:{i}:{j}"), nonempty(&part), "", Kind::Command, Action::Copy(line.clone())).as_compact());
                    }
                }
                if v.translate {
                    if v.screenshot {
                        items.push(again(true));
                    }
                    items.push(open_img);
                }
            }
        }
        items
    }

    /// kbs 关键词：只在知识库里检索，列出相关的段落
    fn kb_search_items(&mut self, q: &str) -> Vec<Item> {
        let mut settings = KbSettings::from_config(&self.cfg);
        let mut items = Vec::new();
        if !settings.is_configured() {
            items.push(hint(
                "还没有设置知识库目录",
                "回车打开设置里的「知识库」页面，添加 Obsidian 库或 Markdown 文件夹",
                Action::OpenSettings(Tab::Knowledge),
            ));
            return items;
        }
        if q.is_empty() {
            items.push(hint(
                "输入关键词，例如：kbs 微隔离 部署",
                "在本地知识库里检索相关段落 · 回车用 Obsidian 打开 · kb 问题 让 AI 根据资料回答",
                Action::Nothing,
            ));
            return items;
        }
        // 列表里多显示一些，每个文件一段
        settings.top_k = 20;
        settings.per_file = 1;
        settings.max_chars = 40_000;
        let ctx = self.ctx.clone();
        self.kb_search.search(&settings, q, &ctx);
        items.push(
            Item::new("kb:ask", format!("让 AI 根据知识库回答：{q}"), format!("检索资料后发给 {}", self.provider_label_for("")), Kind::Ai, Action::AskKb(q.to_string(), false))
                .with_badge("问"),
        );
        match self.kb_search.result_for(&settings, q) {
            None => items.push(hint("正在检索知识库…", "", Action::Nothing)),
            Some(Err(e)) => items.push(hint(&e, "回车打开知识库设置", Action::OpenSettings(Tab::Knowledge))),
            Some(Ok(r)) => {
                self.file_status = Some(format!(
                    "检索 {} 个文件 · {} 个相关 · {:.2} 秒 · 关键词：{}{}",
                    r.files_total,
                    r.files_hit,
                    r.elapsed.as_secs_f32(),
                    r.terms.join(" "),
                    r.note.as_ref().map(|n| format!(" · {n}")).unwrap_or_default()
                ));
                if r.sources.is_empty() {
                    items.push(hint("知识库里没有找到相关内容", "换个关键词试试，比如产品名、命令、报错信息", Action::Nothing));
                }
                for (i, src) in r.sources.iter().enumerate() {
                    items.push(kb_source_item(&format!("kb:{i}"), i + 1, src));
                }
            }
        }
        items
    }

    fn ai_conversation_items(&self, turns: &[Turn]) -> Vec<Item> {
        let Some(last) = turns.last() else { return Vec::new() };
        let width = self.wrap_width();
        let secs = last.finished.unwrap_or_else(Instant::now).duration_since(last.started).as_secs_f32();
        let chars = last.answer.chars().count();
        let thinking = last.reasoning.chars().count();
        let answer = last.answer.trim().to_string();
        let (title, sub, badge, action) = match &last.phase {
            AiPhase::Waiting => (
                if last.kb.is_some() && last.kb_note.is_empty() {
                    "正在检索本地知识库…".to_string()
                } else if thinking == 0 {
                    "等待回复…".to_string()
                } else {
                    format!("思考中… {thinking} 字")
                },
                format!("{} · 回车停止", last.model),
                "等",
                Action::StopAi,
            ),
            AiPhase::Streaming => (
                format!("回答中… {chars} 字"),
                format!("{} · 回车停止", last.model),
                "答",
                Action::StopAi,
            ),
            AiPhase::Done => (
                format!("回答完成 · {secs:.1} 秒 · {chars} 字"),
                format!("回车复制回答 · {}", last.model),
                "完",
                Action::Copy(answer.clone()),
            ),
            AiPhase::Stopped => ("已停止".to_string(), "回车复制已有的回答".to_string(), "停", Action::Copy(answer.clone())),
            AiPhase::Error(e) => (
                format!("出错：{e}"),
                "回车重试 · 检查配置里的 base_url / api_key / model，或网络与代理（ai_proxy）".to_string(),
                "错",
                Action::RetryAi,
            ),
        };
        let mut items = vec![Item::new("ai:header", title, sub, Kind::Ai, action).with_badge(badge)];
        if last.kb.is_some() && !last.kb_note.is_empty() {
            let sub = if last.sources.is_empty() { "换个说法试试，或者用 kbs 关键词 直接搜索资料" } else { "引用的资料列在回答下面，回车打开" };
            items.push(Item::new("ai:kb", last.kb_note.clone(), sub, Kind::Ai, Action::Nothing).with_badge("库").as_compact());
        }
        let finished = matches!(last.phase, AiPhase::Done | AiPhase::Stopped);
        if finished && !answer.is_empty() {
            items.push(Item::new("ai:paste", "粘贴回答到前一个应用", "Cmd+回车 仅复制", Kind::Ai, Action::Paste(answer)).with_badge("贴"));
        }
        if finished {
            items.push(Item::new("ai:retry", "重新生成", "", Kind::Ai, Action::RetryAi).with_badge("重"));
        }
        if !matches!(last.phase, AiPhase::Waiting | AiPhase::Streaming) {
            items.push(Item::new("ai:new", "新对话", "清空上下文，开始新的话题", Kind::Ai, Action::NewAiChat).with_badge("新"));
        }

        // 对话内容：最新的一轮在最上面
        for (ti, t) in turns.iter().enumerate().rev() {
            items.push(
                Item::new(format!("ai:q:{}", t.id), format!("你：{}", clipboard::one_line(&t.question)), "", Kind::Ai, Action::Copy(t.prompt.clone()))
                    .as_compact()
                    .highlighted(),
            );
            if t.answer.trim().is_empty() && !t.reasoning.is_empty() {
                items.push(
                    Item::new(format!("ai:think:{}", t.id), format!("（思考中… {} 字）", t.reasoning.chars().count()), "", Kind::Hint, Action::Nothing)
                        .as_compact(),
                );
            }
            for (li, line) in ai::wrap(t.answer.trim(), width).into_iter().enumerate() {
                items.push(Item::new(format!("ai:a:{}:{li}", t.id), nonempty(&line), "", Kind::Ai, Action::Copy(line)).as_compact());
            }
            // 引用的知识库资料（只显示最新一轮的）
            if ti + 1 == turns.len() && !t.sources.is_empty() && !t.answer.trim().is_empty() {
                for (si, src) in t.sources.iter().enumerate() {
                    items.push(kb_source_item(&format!("ai:src:{}:{si}", t.id), si + 1, src));
                }
            } else if !t.sources.is_empty() {
                items.push(
                    Item::new(format!("ai:srcn:{}", t.id), format!("（引用了 {} 段知识库资料）", t.sources.len()), "", Kind::Hint, Action::Nothing)
                        .as_compact(),
                );
            }
            if ti > 0 {
                items.push(Item::new(format!("ai:sp:{}", t.id), " ", "", Kind::Hint, Action::Nothing).as_compact());
            }
        }
        items
    }

    fn translate_items(&self, text: &str, target: &str) -> Vec<Item> {
        let label = self.provider_label_for(&self.cfg.translate_provider);
        let mut items = Vec::new();
        if let Err(e) = self.ask_options(&self.cfg.translate_provider, String::new()) {
            items.push(hint(&e, "回车打开设置里的「AI 模型」页面，填写 API Key", Action::OpenSettings(Tab::Ai)));
        }
        if text.is_empty() {
            items.push(hint(
                "输入要翻译的文字，例如：fy 今天天气不错",
                &format!(
                    "中文→{}，其他语言→{} · fy ja 你好 指定目标语言（en zh tw ja ko fr de es ru）",
                    self.cfg.translate_to_foreign, self.cfg.translate_to_native
                ),
                Action::Nothing,
            ));
            return items;
        }

        let key = trans_key(target, text);
        let width = self.wrap_width();
        match self.trans.last().filter(|t| t.question == key) {
            Some(t) => {
                let secs = t.finished.unwrap_or_else(Instant::now).duration_since(t.started).as_secs_f32();
                let result = t.answer.trim().to_string();
                let (title, sub, badge, action) = match &t.phase {
                    AiPhase::Waiting | AiPhase::Streaming => (format!("正在翻译成{target}…"), label.clone(), "译", Action::Nothing),
                    AiPhase::Done | AiPhase::Stopped => (
                        format!("译文（{target}）· 回车复制"),
                        format!("{label} · 用时 {secs:.1} 秒"),
                        "译",
                        Action::Copy(result.clone()),
                    ),
                    AiPhase::Error(e) => (
                        format!("翻译失败：{e}"),
                        "回车重试 · 检查模型配置、网络或代理（ai_proxy）".to_string(),
                        "错",
                        Action::Translate(text.to_string(), target.to_string()),
                    ),
                };
                items.push(Item::new("tr:header", title, sub, Kind::Translate, action).with_badge(badge));
                for (i, line) in ai::wrap(&result, width).into_iter().enumerate() {
                    items.push(Item::new(format!("tr:line:{i}"), nonempty(&line), "", Kind::Translate, Action::Copy(line)).as_compact());
                }
                if matches!(t.phase, AiPhase::Done) && !result.is_empty() {
                    items.push(
                        Item::new("tr:paste", "粘贴到前一个应用", "替换选中的文字，或插入到光标处", Kind::Translate, Action::Paste(result))
                            .with_badge("贴"),
                    );
                    items.push(
                        Item::new(
                            "tr:explain",
                            "让 AI 解释这段话",
                            "意思、用法、语气和背景",
                            Kind::Ai,
                            Action::AskAi(
                                format!("解释：{}", clipboard::one_line(text)),
                                format!("解释下面这段话的意思，必要时说明用法、语气和背景，用简体中文回答：\n\n{text}"),
                                true,
                            ),
                        )
                        .with_badge("问"),
                    );
                }
            }
            None => {
                let sub = if self.cfg.translate_live {
                    format!("停止输入后自动翻译 · 回车立即翻译 · {label}")
                } else {
                    format!("回车翻译 · {label}")
                };
                items.push(
                    Item::new(
                        "tr:go",
                        format!("翻译成{target}：{}", clipboard::one_line(text)),
                        sub,
                        Kind::Translate,
                        Action::Translate(text.to_string(), target.to_string()),
                    )
                    .with_badge("译"),
                );
            }
        }
        items
    }

    fn dictation_items(&self) -> Vec<Item> {
        let v = self.dictation.view();
        let width = self.wrap_width();
        let text = v.text.trim().to_string();
        let silence = self.cfg.dictation_silence_secs;
        let mut items = Vec::new();
        match &v.phase {
            DictPhase::Idle => {
                let mode = if self.cfg.dictation_on_device_only { "仅本地识别，不联网" } else { "优先本地识别" };
                items.push(
                    Item::new(
                        "dt:start",
                        "开始听写",
                        format!("语言 {} · {mode} · 说完停顿 {silence} 秒自动结束", self.cfg.dictation_locale),
                        Kind::Dictation,
                        Action::StartDictation,
                    )
                    .with_badge("听"),
                );
            }
            DictPhase::Starting => {
                items.push(Item::new("dt:header", "正在打开麦克风…", "回车结束", Kind::Dictation, Action::StopDictation).with_badge("听"))
            }
            DictPhase::Listening => {
                let title = if text.is_empty() { "正在听，请说话…" } else { "正在听…" };
                let local = if v.on_device { " · 本地识别" } else { "" };
                items.push(
                    Item::new("dt:header", title, format!("停顿 {silence} 秒自动结束 · 回车立即结束{local}"), Kind::Dictation, Action::StopDictation)
                        .with_badge("听"),
                );
            }
            DictPhase::Finishing => {
                items.push(Item::new("dt:header", "正在识别…", "", Kind::Dictation, Action::Nothing).with_badge("听"))
            }
            DictPhase::Done => {
                if text.is_empty() {
                    items.push(
                        Item::new("dt:again", "没有识别到语音，回车重新听写", "检查麦克风，或离近一点再说", Kind::Dictation, Action::StartDictation)
                            .with_badge("听"),
                    );
                } else {
                    items.push(
                        Item::new("dt:paste", "听写完成 · 回车粘贴到前一个应用", "Cmd+回车 仅复制", Kind::Dictation, Action::Paste(text.clone()))
                            .with_badge("贴"),
                    );
                    items.push(Item::new("dt:copy", "复制文字", "", Kind::Dictation, Action::Copy(text.clone())).with_badge("复"));
                    items.push(
                        Item::new("dt:ai", "问 AI", "把听写内容作为问题发给 AI", Kind::Ai, Action::AskAi(text.clone(), text.clone(), true))
                            .with_badge("问"),
                    );
                    items.push(
                        Item::new("dt:tr", "翻译", "", Kind::Translate, Action::SetQuery(format!("fy {}", clipboard::one_line(&text))))
                            .with_badge("译"),
                    );
                    items.push(Item::new("dt:redo", "重新听写", "", Kind::Dictation, Action::StartDictation).with_badge("重"));
                }
            }
            DictPhase::Error(e) => {
                items.push(Item::new("dt:error", format!("听写失败：{e}"), "回车重试", Kind::Dictation, Action::StartDictation).with_badge("错"));
                items.push(
                    Item::new(
                        "dt:mic",
                        "打开「麦克风」权限设置",
                        "用 cargo run 运行时给终端授权，打包后给 RayCN 授权",
                        Kind::Command,
                        Action::OpenUrl(dictation::MIC_SETTINGS.into()),
                    )
                    .with_badge("设"),
                );
                items.push(
                    Item::new("dt:speech", "打开「语音识别」权限设置", "", Kind::Command, Action::OpenUrl(dictation::SPEECH_SETTINGS.into()))
                        .with_badge("设"),
                );
            }
        }
        if !text.is_empty() {
            for (i, line) in ai::wrap(&text, width).into_iter().enumerate() {
                items.push(Item::new(format!("dt:line:{i}"), nonempty(&line), "", Kind::Dictation, Action::Copy(line)).as_compact());
            }
        }
        items.push(
            Item::new("dt:system", "改用系统听写", "在前一个应用里直接启动 macOS 自带的听写", Kind::Dictation, Action::SystemDictation)
                .with_badge("系"),
        );
        items
    }

    fn snippet_items(&self, filter: &str) -> Vec<Item> {
        let mut items = Vec::new();
        let edit = Action::Exec("open".into(), vec!["-t".into(), snippets::path().display().to_string()]);
        if let Some(e) = &self.snippets.error {
            items.push(hint("片段文件有错误，回车打开修改", e, edit.clone()));
        }

        let f = filter.trim().to_lowercase();
        let mut hits: Vec<(i64, usize)> = self
            .snippet_cands
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                if f.is_empty() {
                    return Some((0, i));
                }
                let by_name = self.matcher.score(&c.keys, &f);
                let by_text = self
                    .snippets
                    .list
                    .get(i)
                    .filter(|s| s.text.joined().to_lowercase().contains(&f))
                    .map(|_| 100);
                by_name.max(by_text).map(|s| (s, i))
            })
            .collect();
        if !f.is_empty() {
            hits.sort_by(|a, b| b.0.cmp(&a.0));
        }
        items.extend(hits.into_iter().map(|(_, i)| self.snippet_cands[i].item.clone()));

        if self.snippets.list.is_empty() && f.is_empty() {
            items.push(hint("还没有文本片段", "复制一段文字，然后输入 sn 名称 ;关键词，选「新建片段」", Action::Nothing));
        }

        // 新建：sn 名称 ;关键词（最后一段以 ; 开头时作为关键词）
        if !f.is_empty() {
            let (name, keyword) = split_name_keyword(filter.trim());
            let kw = if keyword.is_empty() {
                "，没有关键词（可以写成 sn 名称 ;关键词）".to_string()
            } else {
                format!("，关键词 {keyword}")
            };
            items.push(
                Item::new(
                    "snip:new",
                    format!("新建片段「{name}」"),
                    format!("内容为当前剪贴板文本{kw}"),
                    Kind::Snippet,
                    Action::AddSnippet(name, keyword),
                )
                .with_badge("新"),
            );
        }
        items.push(
            Item::new("snip:edit", "管理文本片段", "在设置里新建、修改、删除片段，支持 {date} {clipboard} {cursor} 等占位符", Kind::Snippet, Action::OpenSettings(Tab::Snippets))
                .with_badge("编"),
        );
        items
    }

    fn snippet_status(&self) -> String {
        let auto = if !self.cfg.snippet_auto_expand {
            "自动展开已关闭"
        } else {
            match keytap::state() {
                keytap::STATE_RUNNING => "自动展开已开启",
                keytap::STATE_NO_PERMISSION => "自动展开需要「输入监控」权限",
                _ => "自动展开未启动",
            }
        };
        format!("{} 个片段 · {auto} · 回车插入 · Cmd+回车 复制", self.snippets.list.len())
    }

    fn shell_items(&self, cmd: &str) -> Vec<Item> {
        let term = terminal_name(&self.cfg.terminal);
        let history = self.shell.history();
        let mut items = Vec::new();

        if cmd.is_empty() {
            items.push(hint(
                "输入要运行的命令，例如：> ls -la ~/Downloads",
                &format!("回车在这里运行并显示输出 · Cmd+回车 在{term}中运行 · ↑↓ 选择历史命令后按 Tab 填入"),
                Action::Nothing,
            ));
            items.extend(history.iter().take(30).map(|h| history_item(h)));
            return items;
        }

        // 已经运行过这条命令：显示运行状态和输出
        if let Some(run) = self.shell.view().filter(|r| r.cmd == cmd) {
            let secs = run.elapsed.as_secs_f32();
            let n = run.lines.len() + run.dropped;
            let all = run.lines.join("\n");
            let (title, sub, badge, action) = match &run.status {
                ShellStatus::Running => (
                    format!("运行中… {secs:.1} 秒 · 已输出 {n} 行"),
                    "回车停止运行".to_string(),
                    "运",
                    Action::StopShell,
                ),
                ShellStatus::Exited(0) => (
                    format!("完成 · 用时 {secs:.1} 秒 · {n} 行输出"),
                    "回车复制全部输出".to_string(),
                    "完",
                    Action::Copy(all),
                ),
                ShellStatus::Exited(code) => (
                    format!("失败 · 退出码 {code} · 用时 {secs:.1} 秒"),
                    "回车复制全部输出".to_string(),
                    "错",
                    Action::Copy(all),
                ),
                ShellStatus::Signaled => ("被系统信号终止".to_string(), "回车复制全部输出".to_string(), "错", Action::Copy(all)),
                ShellStatus::TimedOut => (
                    format!("超过 {} 秒，已终止", self.shell.timeout_secs()),
                    format!("长时间运行的命令请用 Cmd+回车 在{term}中运行，或在配置中调大 shell_timeout_secs"),
                    "时",
                    Action::Copy(all),
                ),
                ShellStatus::Stopped => ("已停止".to_string(), "回车复制已有输出".to_string(), "停", Action::Copy(all)),
                ShellStatus::Failed(e) => (format!("无法运行：{e}"), "检查配置中的 shell 设置".to_string(), "错", Action::Nothing),
            };
            items.push(Item::new("shell:header", title, sub, Kind::Shell, action).with_badge(badge));

            if run.status != ShellStatus::Running {
                let mut again = Item::new(
                    "shell:again",
                    "重新运行",
                    format!("{cmd} · Cmd+回车 在{term}中运行"),
                    Kind::Shell,
                    Action::RunShell(cmd.to_string()),
                )
                .with_badge("重");
                if shell::is_risky(cmd) {
                    again = again.dangerous();
                }
                items.push(again);
            }

            let skip = run.lines.len().saturating_sub(SHELL_SHOW_LINES);
            let hidden = run.dropped + skip;
            if hidden > 0 {
                items.push(hint(&format!("前面 {hidden} 行已省略"), "回车复制全部输出可以拿到保留的内容", Action::Nothing).as_compact());
            }
            for (i, line) in run.lines.into_iter().enumerate().skip(skip) {
                let title = if line.is_empty() { " ".to_string() } else { line.clone() };
                items.push(Item::new(format!("shell:line:{i}"), title, "", Kind::Shell, Action::Copy(line)).as_compact());
            }
            if n == 0 && run.status != ShellStatus::Running {
                items.push(hint("（没有输出）", "", Action::Nothing).as_compact());
            }
            return items;
        }

        // 还没运行：提供「在这里运行」和「在终端中运行」
        let risky = shell::is_risky(cmd);
        let tty = shell::needs_terminal(cmd);
        let mut inline_sub = format!("回车在这里运行并显示输出 · Cmd+回车 在{term}中运行");
        if tty {
            inline_sub = "这个命令需要输入密码或交互，在这里运行可能会卡住或报错".to_string();
        } else if risky {
            inline_sub = format!("注意：可能有破坏性，需连按两次回车确认 · {inline_sub}");
        }
        let mut inline = Item::new("shell:run", format!("运行  {cmd}"), inline_sub, Kind::Shell, Action::RunShell(cmd.to_string()))
            .with_badge(">_");
        let mut in_term = Item::new(
            "shell:term",
            format!("在{term}中运行  {cmd}"),
            "打开新的终端窗口执行，适合需要输入密码、交互或长时间运行的命令",
            Kind::Shell,
            Action::RunInTerminal(cmd.to_string()),
        )
        .with_badge("终");
        if risky {
            inline = inline.dangerous();
            in_term = in_term.dangerous();
        }
        if tty {
            items.push(in_term);
            items.push(inline);
        } else {
            items.push(inline);
            items.push(in_term);
        }

        let lower = cmd.to_lowercase();
        items.extend(
            history
                .iter()
                .filter(|h| h.as_str() != cmd && h.to_lowercase().contains(&lower))
                .take(20)
                .map(|h| history_item(h)),
        );
        items
    }

    /// 搜索框为空时：先显示使用方法，下面再显示常用项（条数由配置 home_recent 控制，0 = 不显示）
    fn home_items(&self) -> Vec<Item> {
        let tips = vec![
            hint("应用搜索：中文 / 拼音 / 首字母", "例如 wx → 微信、xtsz → 系统设置、vsc → Visual Studio Code", Action::SetQuery("xtsz".into())),
            hint(
                "AI 对话：ai 问题（或 ? 开头）",
                &format!("DeepSeek / 通义 / Kimi / 本地 Ollama 等，Tab 切换模型{}", hk_hint(&self.cfg.ai_hotkey)),
                Action::SetQuery("ai ".into()),
            ),
            hint(
                "截图识别文字 / 截图翻译",
                &format!(
                    "框选屏幕区域，本机识别文字并复制；截图翻译会接着用大模型翻译 · 回车开始截图{}",
                    hk_hint(&[self.cfg.ocr_hotkey.trim(), self.cfg.ocr_translate_hotkey.trim()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" / "))
                ),
                Action::Screenshot(false),
            ),
            hint(
                "知识库：kb 问题",
                "先检索本地知识库（Obsidian / LLM Wiki / Markdown 文件夹），再让 AI 根据资料回答 · kbs 关键词 只搜索资料",
                Action::SetQuery("kb ".into()),
            ),
            hint(
                "翻译：fy 文字",
                &format!("大模型翻译，中文→英文、外文→中文，fy ja 你好 指定语言{}", hk_hint(&self.cfg.translate_hotkey).replace("快捷键", "翻译选中文本")),
                Action::SetQuery("fy ".into()),
            ),
            hint(
                "听写：dt",
                &format!("macOS 本地语音识别，说完自动结束，回车粘贴{}", hk_hint(&self.cfg.dictation_hotkey)),
                Action::SetQuery("dt ".into()),
            ),
            hint("计算与换算：直接输入", "1024*3/4、10 km to mi、100 美元、东京时间、100 天后、0xff、15% of 200", Action::SetQuery("100 美元".into())),
            hint("运行命令：> 命令", "例如 > brew update、> du -sh ~/Downloads；Cmd+回车 在终端中运行", Action::SetQuery("> ".into())),
            hint("文件搜索：直接输入文件名，或 f 关键词", "支持拼音（f jl → 简历）、f 报告 .pdf、f #图片；Cmd+Y 预览，fc 搜内容", Action::SetQuery("f ".into())),
            hint("网页搜索：bd 百度 / by 必应 / so 360 / gg Google", "例如 bd 今天天气；任意输入的末尾都有这几个搜索引擎", Action::SetQuery("bd ".into())),
            hint("文本片段：sn 关键词", "常用文本一键插入；在任意应用输入 ;mail 这样的关键词自动展开", Action::SetQuery("sn ".into())),
            hint("剪贴板历史：cb", "文字、图片、文件都会记录；回车粘贴到前一个应用，cb 图片 只看图片", Action::SetQuery("cb ".into())),
            hint("Emoji：em 关键词", "例如 em 笑、em xin、em 猫，回车插入", Action::SetQuery("em ".into())),
            hint("窗口管理：左半屏、最大化…", "或者直接用 Ctrl+Option+方向键 / 回车", Action::SetQuery("窗口".into())),
            hint("系统命令：锁屏、保持唤醒、Wi-Fi、音量、深色模式…", "例如 sp（锁屏）、保持唤醒、音量 30、quit 微信（退出应用）", Action::SetQuery("quit ".into())),
            hint("脚本命令：兼容 Raycast", "把带 @raycast 注释的脚本放进脚本文件夹就能搜到；设置 →「脚本命令」", Action::OpenSettings(Tab::Scripts)),
            hint("更多操作：Cmd+K", "选中任意一项按 Cmd+K（或右键）：复制路径、用其他应用打开、显示简介、移到废纸篓…", Action::Nothing),
            hint("快捷链接：tb 机械键盘", "淘宝、京东、小红书、地图…可以在设置里自己加网址和搜索模板", Action::SetQuery("tb ".into())),
            hint("置顶 / 别名 / 应用快捷键", "选中某一项后 Cmd+Shift+P 置顶，Cmd+Shift+E 设置别名和快捷键", Action::OpenSettings(Tab::Custom)),
            hint("设置：Cmd+逗号", "快捷键、大模型、文本片段、文件搜索等都在这里改，保存后立即生效", Action::OpenSettings(Tab::General)),
        ];
        let mut items = if self.cfg.home_show_tips { tips } else { Vec::new() };

        // 置顶
        let pinned: Vec<Item> = self
            .cfg
            .item_custom
            .iter()
            .filter(|c| c.pinned)
            .filter_map(|c| self.find_item(&c.id))
            .map(|it| self.decorate(it))
            .collect();
        let pinned_ids: Vec<String> = pinned.iter().map(|i| i.id.clone()).collect();
        if !pinned.is_empty() {
            let mut header = Item::new("hint:home-pinned", "", "", Kind::Hint, Action::Nothing).as_compact();
            header.title = "—— 置顶 ——".into();
            items.push(header);
            items.extend(pinned);
        }

        let n = self.cfg.home_recent;
        let mut used: Vec<(u32, &Candidate)> = self
            .all_cands()
            .filter(|c| !pinned_ids.contains(&c.item.id))
            .map(|c| (self.usage.get(&c.item.id), c))
            .filter(|(n, _)| *n > 0)
            .collect();
        if n > 0 && !used.is_empty() {
            used.sort_by(|a, b| b.0.cmp(&a.0));
            let mut header = Item::new("hint:home-recent", "常用", "", Kind::Hint, Action::Nothing).as_compact();
            header.title = "—— 常用 ——".into();
            items.push(header);
            let recent: Vec<Item> = used.into_iter().take(n).map(|(_, c)| self.decorate(c.item.clone())).collect();
            items.extend(recent);
        }
        if items.is_empty() {
            items.push(hint(
                "输入以搜索应用、文件、命令…",
                "选中某一项后 Cmd+Shift+P 置顶，会显示在这里 · Cmd+, 打开设置",
                Action::Nothing,
            ));
        }
        items
    }

    // ───────────────────────── 动作 ─────────────────────────

    fn activate(&mut self, idx: usize, alt: bool) {
        let Some(item) = self.items.get(idx).cloned() else { return };
        self.activate_item(item, alt, false);
    }

    /// 执行一个结果；`confirmed` = 已经确认过（动作面板里确认的危险操作）
    fn activate_item(&mut self, item: Item, alt: bool, confirmed: bool) {
        if item.dangerous && !confirmed && self.confirm.as_deref() != Some(item.id.as_str()) {
            self.confirm = Some(item.id.clone());
            self.status = format!("再按一次回车确认：{}", item.title);
            return;
        }
        self.confirm = None;

        if item.id.starts_with("app:") || item.id.starts_with("cmd:") || item.id.starts_with("snip:") || item.id.starts_with("ai:cmd:") || item.id.starts_with("emoji:") || item.id.starts_with("link:") || item.id.starts_with("script:/") {
            self.usage.bump(&item.id);
        }

        let mut hide = true;
        let mut paste = false;
        let mut refresh = false;
        match &item.action {
            Action::Open(p) => {
                if crate::cloud::is_cloud_path(p) {
                    // lazydrive 网盘：没挂载时先让守护进程下载到缓存
                    crate::cloud::open_in_background(p.clone(), alt)
                } else if alt {
                    platform::reveal(p)
                } else {
                    platform::open_path(p)
                }
            }
            Action::OpenUrl(u) => platform::open_url(u),
            Action::RunScript(i) => match self.scripts.list.get(*i).cloned() {
                None => {
                    self.status = "这个脚本已经不存在了".into();
                    hide = false;
                    refresh = true;
                }
                Some(s) => {
                    if alt && !s.has_required_args() {
                        hide = self.run_script(*i, vec![String::new(); s.args.len()], true);
                    } else if !s.args.is_empty() {
                        // 有参数：逐个输入
                        self.arg_mode = Some(ArgMode {
                            script: *i,
                            values: vec![String::new(); s.args.len()],
                            cur: 0,
                        });
                        self.script_output = None;
                        self.query.clear();
                        self.last_query.clear();
                        self.selected = 0;
                        hide = false;
                        refresh = true;
                    } else {
                        hide = self.run_script(*i, Vec::new(), false);
                    }
                }
            },
            Action::ScriptArgEnter => {
                hide = self.arg_enter();
            }
            Action::ScriptArgChoose(value) => {
                if let Some(m) = &mut self.arg_mode {
                    m.values[m.cur] = value.clone();
                }
                hide = self.arg_enter();
            }
            Action::OpenQuicklink(i, arg) => match self.cfg.quicklinks.get(*i).cloned() {
                None => {
                    self.status = "这个快捷链接已经不存在了".into();
                    hide = false;
                    refresh = true;
                }
                Some(l) => {
                    if l.needs_query() && arg.trim().is_empty() {
                        // 需要输入内容：填入「关键词 空格」
                        self.query = format!("{} ", l.prefix());
                        self.cursor_to_end = true;
                        hide = false;
                    } else if let Err(e) = l.open(arg) {
                        self.status = e;
                        hide = false;
                    }
                }
            },
            Action::Copy(s) => {
                if platform::copy_text(s) {
                    self.status = format!("已复制：{}", clipboard::one_line(s));
                } else {
                    self.status = "复制到剪贴板失败".into();
                    hide = false;
                }
            }
            Action::Paste(s) => {
                if !platform::copy_text(s) {
                    self.status = "复制到剪贴板失败".into();
                    hide = false;
                } else if alt || !self.cfg.clipboard_paste {
                    self.status = "已复制".into();
                } else if !platform::ax_trusted() {
                    self.status = format!("已复制。{}", window::ACCESSIBILITY_HINT);
                    window::open_accessibility_settings();
                    hide = false;
                } else {
                    paste = true;
                }
            }
            Action::PasteClip(entry) => match clipboard::write_entry(entry) {
                Err(e) => {
                    self.status = e;
                    hide = false;
                }
                Ok(()) => {
                    if alt || !self.cfg.clipboard_paste {
                        self.status = "已复制".into();
                    } else if !platform::ax_trusted() {
                        self.status = format!("已复制。{}", window::ACCESSIBILITY_HINT);
                        window::open_accessibility_settings();
                        hide = false;
                    } else {
                        paste = true;
                    }
                }
            },
            Action::DeleteClip(entry) => {
                if let Some(c) = &self.clip {
                    c.remove(entry);
                }
                self.status = "已删除这条记录".into();
                hide = false;
                refresh = true;
            }
            Action::QuitApp(pid, name) => {
                hide = false;
                if platform::terminate_app(*pid, alt) {
                    self.status = if alt { format!("已强制退出 {name}") } else { format!("已请求退出 {name}") };
                } else {
                    self.status = format!("{name} 没有响应退出请求，可以用 Cmd+回车 强制退出");
                }
                self.refresh_at = Some(Instant::now() + Duration::from_millis(700));
                self.ctx.request_repaint_after(Duration::from_millis(720));
            }
            Action::Caffeinate(on) => match platform::set_caffeinate(*on) {
                Ok(()) => {
                    let msg = if *on { "已开启保持唤醒，Mac 不会自动睡眠" } else { "已停止保持唤醒" };
                    self.status = msg.into();
                    platform::notify("RayCN", msg);
                }
                Err(e) => {
                    self.status = e;
                    hide = false;
                }
            },
            Action::ClearClipboard => {
                if let Some(c) = &self.clip {
                    c.clear();
                }
                self.status = "剪贴板历史已清空".into();
                hide = false;
                refresh = true;
            }
            Action::Window(layout) => {
                let pid = self.shared.prev_pid.load(Ordering::SeqCst);
                if pid <= 0 || pid == own_pid() {
                    self.status = "没有可调整的窗口：先切换到目标应用，再唤起 RayCN".into();
                    hide = false;
                } else if let Err(e) = window::apply(*layout, pid) {
                    self.status = e;
                    hide = false;
                }
            }
            Action::InsertSnippet(i) => match self.snippets.list.get(*i) {
                None => {
                    self.status = "片段不存在（文件可能刚被修改过）".into();
                    hide = false;
                    refresh = true;
                }
                Some(s) => {
                    let tpl = s.text.joined();
                    if alt {
                        let text = snippets::expand_for_copy(&tpl);
                        if platform::copy_text(&text) {
                            self.status = format!("已复制：{}", clipboard::one_line(&text));
                        } else {
                            self.status = "复制到剪贴板失败".into();
                            hide = false;
                        }
                    } else if !platform::ax_trusted() {
                        let text = snippets::expand_for_copy(&tpl);
                        platform::copy_text(&text);
                        self.status = format!("已复制。{}", window::ACCESSIBILITY_HINT);
                        window::open_accessibility_settings();
                        hide = false;
                    } else {
                        snippets::insert(tpl, Duration::from_millis(250));
                    }
                }
            },
            Action::AddSnippet(name, keyword) => {
                hide = false;
                refresh = true;
                let text = platform::read_text();
                match text {
                    Some(t) if !t.trim().is_empty() => match self.snippets.add(name, keyword, t) {
                        Ok(()) => {
                            self.after_snippets_changed();
                            self.status = if keyword.is_empty() {
                                format!("已新建片段「{name}」")
                            } else {
                                format!("已新建片段「{name}」，关键词 {keyword}")
                            };
                            self.query = "sn ".into();
                            self.cursor_to_end = true;
                        }
                        Err(e) => self.status = e,
                    },
                    _ => self.status = "剪贴板里没有文本：先复制要保存的内容".into(),
                }
            }
            Action::AskAi(q, prompt, new) => {
                hide = false;
                refresh = true;
                match self.ask_options("", self.cfg.ai_system_prompt.clone()) {
                    Ok(opts) => {
                        let ctx = self.ctx.clone();
                        let turns = self.cfg.ai_history_turns;
                        self.chat.ask(opts, q.clone(), prompt.clone(), *new, turns, &ctx);
                        if ai_query(self.query.trim_start()) != Some(q.as_str()) {
                            self.query = format!("ai {q}");
                            self.cursor_to_end = true;
                        }
                        self.selected = 0;
                    }
                    Err(e) => self.status = e,
                }
            }
            Action::AskKb(q, new) => {
                hide = false;
                refresh = true;
                let settings = KbSettings::from_config(&self.cfg);
                if !settings.is_configured() {
                    self.status = "还没有设置知识库目录：Cmd+, 打开设置 →「知识库」".into();
                } else {
                    match self.ask_options("", self.cfg.ai_system_prompt.clone()) {
                        Ok(opts) => {
                            let ctx = self.ctx.clone();
                            let turns = self.cfg.ai_history_turns;
                            self.chat.ask_kb(opts, q.clone(), settings, *new, turns, &ctx);
                            if ai_query(self.query.trim_start()) != Some(q.as_str()) {
                                self.query = format!("kb {q}");
                                self.cursor_to_end = true;
                            }
                            self.selected = 0;
                        }
                        Err(e) => self.status = e,
                    }
                }
            }
            Action::RetryAi => {
                hide = false;
                refresh = true;
                match self.ask_options("", self.cfg.ai_system_prompt.clone()) {
                    Ok(opts) => {
                        let ctx = self.ctx.clone();
                        let turns = self.cfg.ai_history_turns;
                        self.chat.retry(opts, turns, &ctx);
                        self.selected = 0;
                    }
                    Err(e) => self.status = e,
                }
            }
            Action::StopAi => {
                self.chat.stop();
                self.status = "已停止".into();
                hide = false;
                refresh = true;
            }
            Action::NewAiChat => {
                self.chat.clear();
                self.query = if is_kb_query(self.query.trim_start()) { "kb ".into() } else { "ai ".into() };
                self.cursor_to_end = true;
                self.status = "已开始新对话".into();
                hide = false;
                refresh = true;
            }
            Action::AiCommand(i) => {
                hide = false;
                refresh = true;
                if let Some(command) = self.cfg.ai_commands.get(*i).cloned() {
                    let clip = platform::read_text();
                    let empty = clip.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true);
                    if command.prompt.contains("{clipboard}") && empty {
                        self.status = "剪贴板里没有文本：先复制要处理的内容".into();
                    } else {
                        let prompt = snippets::expand(&command.prompt, clip.as_deref()).text;
                        match self.ask_options(&command.provider, self.cfg.ai_system_prompt.clone()) {
                            Ok(opts) => {
                                let ctx = self.ctx.clone();
                                self.chat.ask(opts, format!("【{}】", command.name), prompt, true, 0, &ctx);
                                self.query = "ai ".into();
                                self.cursor_to_end = true;
                                self.selected = 0;
                            }
                            Err(e) => self.status = e,
                        }
                    }
                }
            }
            Action::Translate(text, target) => {
                hide = false;
                refresh = true;
                self.start_translate(text, target);
            }
            Action::StartDictation => {
                hide = false;
                refresh = true;
                self.start_dictation();
            }
            Action::Screenshot(t) => {
                // 下面会先隐藏窗口，截图线程等窗口消失后再开始框选
                self.shared.screenshot(*t, true);
            }
            Action::OcrImage(p, t) => {
                hide = false;
                refresh = true;
                self.start_ocr(p.clone(), *t, false, false);
            }
            Action::OcrClipboard(t) => {
                hide = false;
                refresh = true;
                match clipboard_image_for_ocr() {
                    Ok(p) => self.start_ocr(p, *t, false, false),
                    Err(e) => self.status = e,
                }
            }
            Action::OcrTranslate => {
                hide = false;
                refresh = true;
                let mut job = None;
                if let Some(v) = self.ocr.as_mut() {
                    v.translate = true;
                    if let Some(Ok(r)) = &v.result {
                        if !r.text.is_empty() {
                            job = Some((r.text.clone(), v.target.clone()));
                        }
                    }
                }
                if let Some((text, target)) = job {
                    self.start_translate(&text, &target);
                }
                self.selected = 0;
            }
            Action::StopDictation => {
                hide = false;
                refresh = true;
                self.dictation.stop();
            }
            Action::SystemDictation => {
                dictation::system_dictation_later(Duration::from_millis(350));
            }
            Action::OpenSettings(tab) => {
                self.open_settings(*tab);
                return;
            }
            Action::RunShell(cmd) => {
                if alt {
                    shell::run_in_terminal(cmd, &self.cfg.terminal);
                    self.shell.add_history(cmd);
                } else {
                    self.shell.run(cmd, &self.ctx);
                    self.selected = 0;
                    self.scroll_to_selected = true;
                    self.status = format!("正在运行：{cmd}");
                    hide = false;
                    refresh = true;
                }
            }
            Action::RunInTerminal(cmd) => {
                shell::run_in_terminal(cmd, &self.cfg.terminal);
                self.shell.add_history(cmd);
            }
            Action::StopShell => {
                self.shell.stop();
                self.script_runner.stop();
                self.status = "已停止".into();
                hide = false;
            }
            Action::Osascript(s) => platform::osascript(s),
            Action::Exec(p, args) => platform::exec(p, args),
            Action::SetQuery(q) => {
                self.query = q.clone();
                self.cursor_to_end = true;
                hide = false;
            }
            Action::Rescan => {
                self.start_scan();
                self.status = "正在重新扫描应用…".into();
                hide = false;
            }
            Action::Quit => {
                platform::close_quick_look();
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            Action::Cloud(op) => crate::cloud::run_op(if alt { op.alt() } else { op.clone() }),
            Action::Nothing => hide = false,
        }

        if refresh {
            self.refresh();
        }
        if hide {
            self.hide();
        }
        if paste {
            platform::paste_later(Duration::from_millis(250));
        }
    }

    fn hide(&mut self) {
        // 记住这次的搜索，过一会儿再打开时恢复（脚本参数输入、空的或只有前缀的不保留）。
        // 窗口显示时 kept 一定是空的（on_show 里取走了），所以输入框为空时什么都不用做；
        // 这样已经隐藏后再调用一次 hide 也不会把保留的搜索清掉
        if self.cfg.keep_search_secs > 0 && self.arg_mode.is_none() && worth_keeping(&self.query) {
            self.kept = Some(KeptSearch {
                query: self.query.clone(),
                selected: self.selected,
                selected_id: self.items.get(self.selected).map(|it| it.id.clone()),
                at: Instant::now(),
            });
        }
        if self.dictation.is_active() {
            self.dictation.cancel();
        }
        self.panel = None;
        self.arg_mode = None;
        self.script_output = None;
        self.trans_pending = None;
        self.was_focused = false;
        self.confirm = None;
        self.query.clear();
        self.last_query.clear();
        self.selected = 0;
        self.refresh();
        platform::hide();
    }

    fn on_show(&mut self, ctx: &egui::Context) {
        self.reload_snippets();
        if self.scripts.rescan_if_stale(Duration::from_secs(3)) {
            self.rebuild_script_cands();
        }
        let pending = self.shared.pending_query.lock().ok().and_then(|mut g| g.take());
        let captured = self.shared.captured.lock().ok().and_then(|mut g| g.take());
        let keep = Duration::from_secs(self.cfg.keep_search_secs);
        let kept = self.kept.take().filter(|k| self.cfg.keep_search_secs > 0 && k.at.elapsed() <= keep);
        // 识别结果也和搜索一样保留一段时间
        if self.ocr.as_ref().is_some_and(|v| self.cfg.keep_search_secs == 0 || v.started.elapsed() > keep) {
            self.ocr = None;
        }
        // 刚截好的图优先，其次是快捷键指定的内容（AI 对话等），最后恢复上次的搜索
        let restored = match (captured.is_some(), pending) {
            (true, _) => {
                self.query.clear();
                None
            }
            (false, Some(p)) => {
                self.query = p;
                None
            }
            (false, None) => {
                self.query.clear();
                kept
            }
        };
        if let Some(k) = &restored {
            self.query = k.query.clone();
        }
        self.last_query = self.query.clone();
        self.cursor_to_end = true;
        self.select_all_query = restored.is_some();
        self.selected = 0;
        self.confirm = None;
        self.was_focused = false;
        if self.shared.start_dictation.swap(false, Ordering::SeqCst) {
            self.start_dictation();
        }
        if let Some(c) = captured {
            self.start_ocr(c.path, c.translate, true, c.no_permission);
        }
        self.refresh();
        if let Some(k) = restored {
            // 回到上次选中的那一项
            self.selected = k
                .selected_id
                .as_ref()
                .and_then(|id| self.items.iter().position(|it| &it.id == id))
                .unwrap_or(k.selected)
                .min(self.items.len().saturating_sub(1));
            self.scroll_to_selected = true;
            self.status = format!("已恢复 {} 前的搜索 · 直接输入替换 · Esc 清空", ago(k.at.elapsed()));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn handle_blur(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused);
        if let Some(f) = focused {
            if self.was_focused && !f && self.cfg.hide_on_blur {
                self.hide();
            }
            self.was_focused = f;
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        const NUMS: [Key; 9] = [
            Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5,
            Key::Num6, Key::Num7, Key::Num8, Key::Num9,
        ];

        // 动作面板打开时，按键都交给面板
        if self.panel.is_some() {
            self.handle_panel_keys(ctx);
            return;
        }

        // Cmd+Shift+P 置顶 / 取消置顶；Cmd+Shift+E 设置别名和快捷键；Cmd+K 动作面板
        let (pin, edit_custom, open_panel) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::P),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::E),
                i.consume_key(Modifiers::COMMAND, Key::K),
            )
        });
        if open_panel {
            let sel = self.selected;
            self.open_panel(sel);
            return;
        }

        // 脚本参数输入：Tab 下一个，Shift+Tab 上一个，Esc 取消
        if self.arg_mode.is_some() {
            let (back_tab, tab, esc) = ctx.input_mut(|i| {
                (
                    i.consume_key(Modifiers::SHIFT, Key::Tab),
                    i.consume_key(Modifiers::NONE, Key::Tab),
                    i.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            let cur = self.arg_mode.as_ref().map(|m| m.cur).unwrap_or(0);
            if esc {
                let title = self
                    .arg_mode
                    .as_ref()
                    .and_then(|m| self.scripts.list.get(m.script))
                    .map(|s| s.title.clone())
                    .unwrap_or_default();
                self.arg_mode = None;
                self.query = title;
                self.cursor_to_end = true;
                return;
            }
            if back_tab {
                if cur > 0 {
                    self.sync_arg_value();
                    self.arg_goto(cur - 1);
                }
                return;
            }
            if tab {
                self.sync_arg_value();
                self.arg_goto(cur + 1);
                return;
            }
        }
        if pin || edit_custom {
            match self.items.get(self.selected).cloned() {
                Some(item) if custom::customizable(&item.id) => {
                    if pin {
                        self.toggle_pin(&item);
                    } else {
                        let title = self.find_item(&item.id).map(|i| i.title).unwrap_or_else(|| item.title.clone());
                        self.open_settings_with(Tab::Custom, Some((item.id.clone(), title)));
                    }
                }
                _ => self.status = "这一项不能置顶或设置别名（应用、命令、快捷链接、片段、AI 命令、文件可以）".into(),
            }
            return;
        }

        // 文件：Cmd+Y 快速预览，Shift+Cmd+C 复制路径
        // （Cmd+C 会被转换成「复制」事件而不是按键事件，所以这里检查复制事件 + Shift）
        let selected_path = match self.items.get(self.selected).map(|it| &it.action) {
            Some(Action::Open(p)) => Some(p.clone()),
            _ => None,
        };
        if let Some(path) = selected_path {
            let (quicklook, copy_path) = ctx.input_mut(|i| {
                let ql = i.consume_key(Modifiers::COMMAND, Key::Y);
                let cp = (i.modifiers.command && i.modifiers.shift && i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
                    | i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::C);
                if cp {
                    i.events.retain(|e| !matches!(e, egui::Event::Copy));
                }
                (ql, cp)
            });
            if quicklook {
                self.start_quick_look(&path);
                return;
            }
            if copy_path {
                if platform::copy_text(&path.display().to_string()) {
                    self.status = format!("已复制路径：{}", pretty_path(&path));
                }
                return;
            }
        }

        let file_mode = file_query(self.query.trim_start()).is_some();
        let shell_mode = shell_query(self.query.trim_start()).is_some();
        let ai_mode = ai_query(self.query.trim_start()).is_some();
        let clip_mode = clip_query(self.query.trim_start()).is_some();
        let (down, up, cmd_enter, enter, esc, num, tab, open_settings, delete) = ctx.input_mut(|i| {
            let down = i.consume_key(Modifiers::NONE, Key::ArrowDown) | i.consume_key(Modifiers::CTRL, Key::N);
            let up = i.consume_key(Modifiers::NONE, Key::ArrowUp) | i.consume_key(Modifiers::CTRL, Key::P);
            let cmd_enter = i.consume_key(Modifiers::COMMAND, Key::Enter);
            let open_settings = i.consume_key(Modifiers::COMMAND, Key::Comma);
            let delete = clip_mode && (i.consume_key(Modifiers::COMMAND, Key::Backspace) | i.consume_key(Modifiers::COMMAND, Key::Delete));
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            let esc = i.consume_key(Modifiers::NONE, Key::Escape);
            let mut num = None;
            for (k, key) in NUMS.iter().enumerate() {
                if i.consume_key(Modifiers::COMMAND, *key) {
                    num = Some(k);
                }
            }
            let tab = (file_mode || shell_mode || ai_mode) && i.consume_key(Modifiers::NONE, Key::Tab);
            (down, up, cmd_enter, enter, esc, num, tab, open_settings, delete)
        });

        // 剪贴板历史里 Cmd+Delete 删除选中的记录
        if delete {
            if let Some(Action::PasteClip(e)) = self.items.get(self.selected).map(|it| it.action.clone()) {
                let sel = self.selected;
                if let Some(c) = &self.clip {
                    c.remove(&e);
                }
                self.status = "已删除这条记录".into();
                self.refresh();
                self.selected = sel.min(self.items.len().saturating_sub(1));
            }
            return;
        }

        if open_settings {
            self.open_settings(Tab::General);
            return;
        }

        if tab {
            if file_mode {
                // 文件搜索中按 Tab 切换排序方式
                self.file_sort = self.file_sort.toggle();
                self.selected = 0;
                self.scroll_to_selected = true;
                self.refresh();
            } else if ai_mode {
                // AI 对话中按 Tab 切换模型
                let n = self.cfg.ai_providers.len();
                if n > 0 {
                    self.ai_provider = (self.ai_provider + 1) % n;
                }
                self.status = format!("已切换到 {}", self.provider_label_for(""));
                self.refresh_keep();
            } else {
                // 运行命令时按 Tab 把选中的历史命令填入输入框（没选中就取第一条）
                let pick = |it: &Item| match &it.action {
                    Action::SetQuery(q) => Some(q.clone()),
                    _ => None,
                };
                let fill = self
                    .items
                    .get(self.selected)
                    .and_then(pick)
                    .or_else(|| self.items.iter().find_map(pick));
                if let Some(q) = fill {
                    self.query = q;
                    self.cursor_to_end = true;
                }
            }
            return;
        }

        let n = self.items.len();
        if n > 0 {
            if down {
                self.selected = (self.selected + 1) % n;
                self.scroll_to_selected = true;
                self.confirm = None;
            }
            if up {
                self.selected = (self.selected + n - 1) % n;
                self.scroll_to_selected = true;
                self.confirm = None;
            }
        }

        if esc {
            if self.script_output.is_some() && self.query.is_empty() {
                // 脚本输出：返回首页
                self.script_output = None;
                self.refresh();
            } else if self.ocr.is_some() && self.query.is_empty() {
                // 识别结果：返回首页
                self.ocr = None;
                self.refresh();
            } else if self.query.is_empty() {
                self.hide();
            } else {
                self.query.clear();
            }
            return;
        }

        if let Some(k) = num {
            if k < n {
                self.selected = k;
                self.activate(k, false);
            }
        } else if cmd_enter {
            self.activate(self.selected, true);
        } else if enter {
            self.activate(self.selected, false);
        }
    }

    // ───────────────────────── 绘制 ─────────────────────────

    /// 返回（被点击的行, 鼠标悬停的行）
    /// 返回（点击的行, 鼠标悬停的行, 右键点击的行, 动作面板里点击的操作）
    fn draw(&mut self, ctx: &egui::Context) -> (Option<usize>, Option<usize>, Option<usize>, Option<usize>) {
        let mut clicked = None;
        let mut hovered = None;
        let mut right_clicked = None;
        let t = theme::get();

        let frame = egui::Frame::none()
            .fill(theme::alpha(t.bg, theme::opacity()))
            .rounding(14.0)
            .stroke(Stroke::new(1.0_f32, t.border));

        let (footer_msg, footer_color) = match (&self.error, &self.file_status) {
            (Some(e), _) => (e.clone(), t.danger),
            (None, Some(f)) => (f.clone(), t.text_dim),
            (None, None) => (self.status.clone(), t.text_faint),
        };
        let footer_right = if self.panel.is_some() {
            "↑↓ 选择 · 回车 执行 · Esc 关闭"
        } else if self.arg_mode.is_some() {
            "回车 下一个 / 运行 · Tab 下一个 · Esc 取消"
        } else {
            match self.items.get(self.selected).map(|it| &it.action) {
                Some(Action::Open(_)) => "回车 打开 · Cmd+回车 显示位置 · Cmd+Y 预览 · Cmd+K 更多",
                _ => "↑↓ 选择 · 回车 打开 · Cmd+K 更多操作 · Cmd+, 设置",
            }
        };
        // 脚本参数输入时，搜索框显示参数名，密码参数不显示内容
        let (placeholder, password) = match self.arg_mode.as_ref().and_then(|m| self.scripts.list.get(m.script).map(|s| (m, s))) {
            Some((m, s)) => match s.args.get(m.cur) {
                Some(a) => {
                    let name = if a.placeholder.is_empty() { format!("参数 {}", m.cur + 1) } else { a.placeholder.clone() };
                    let name = match a.kind {
                        ArgKind::Dropdown => format!("{name}：输入筛选，回车选择"),
                        _ if a.optional => format!("{name}（可选）"),
                        _ => name,
                    };
                    (format!("{} › {name}", s.title), a.kind == ArgKind::Password)
                }
                None => (String::new(), false),
            },
            None => ("搜索应用、命令、文件，或输入算式…".to_string(), false),
        };
        let items = &self.items;
        let icons = &self.icons;
        let show_icons = self.cfg.show_icons;
        let selected = self.selected;
        let scroll = self.scroll_to_selected;
        let confirm = self.confirm.clone();
        let query = &mut self.query;
        let cursor_to_end = &mut self.cursor_to_end;
        let select_all = &mut self.select_all_query;

        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let w = ui.available_width();

            // 搜索框
            ui.allocate_ui_with_layout(Vec2::new(w, SEARCH_H), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(20.0);
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                let c = r.center() - Vec2::new(2.0, 2.0);
                let st = Stroke::new(2.0_f32, t.text_dim);
                ui.painter().circle_stroke(c, 7.0, st);
                ui.painter().line_segment([c + Vec2::new(5.0, 5.0), c + Vec2::new(10.0, 10.0)], st);
                ui.add_space(12.0);

                let out = egui::TextEdit::singleline(&mut *query)
                    .id(egui::Id::new(SEARCH_ID))
                    .password(password)
                    .hint_text(egui::RichText::new(placeholder.as_str()).color(t.text_faint))
                    .font(FontId::proportional(22.0))
                    .text_color(t.text)
                    .frame(false)
                    .desired_width(ui.available_width() - 20.0)
                    .show(ui);
                out.response.request_focus();

                // 程序修改了搜索内容后，把光标移到末尾
                // 恢复上次搜索时全选，直接输入就会替换
                if *cursor_to_end || *select_all {
                    let rid = out.response.id;
                    let mut state = out.state;
                    let end = egui::text::CCursor::new(query.chars().count());
                    let range = if *select_all {
                        egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)
                    } else {
                        egui::text::CCursorRange::one(end)
                    };
                    state.cursor.set_char_range(Some(range));
                    state.store(ui.ctx(), rid);
                    *cursor_to_end = false;
                    *select_all = false;
                }
            });

            let (sep, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
            ui.painter().rect_filled(sep, 0.0, t.border);

            // 结果列表
            let list_h = (ui.available_height() - FOOTER_H).max(ROW_H);
            egui::ScrollArea::vertical()
                .id_salt("raycn-results")
                .max_height(list_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    if items.is_empty() {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(egui::RichText::new("没有找到结果").color(t.text_faint).size(15.0));
                        });
                    }
                    let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
                    for (idx, item) in items.iter().enumerate() {
                        let row_h = if item.compact { COMPACT_ROW_H } else { ROW_H };
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                        if resp.hovered() && moved {
                            hovered = Some(idx);
                        }
                        if resp.clicked() {
                            clicked = Some(idx);
                        }
                        if resp.secondary_clicked() {
                            right_clicked = Some(idx);
                        }
                        if idx == selected && scroll {
                            resp.scroll_to_me(None);
                        }
                        let confirming = confirm.as_deref() == Some(item.id.as_str());
                        // show_icons 只管应用图标；文件缩略图、剪贴板图片由各自的设置控制
                        let icon = if show_icons || item.kind != Kind::App { item.icon.as_ref().and_then(|p| icons.get(p)) } else { None };
                        paint_row(ui, rect, item, idx, idx == selected, confirming, icon);
                    }
                    ui.add_space(6.0);
                });

            // 底栏
            let (fr, _) = ui.allocate_exact_size(Vec2::new(w, FOOTER_H), Sense::hover());
            let p = ui.painter();
            p.line_segment([fr.left_top(), fr.right_top()], Stroke::new(1.0_f32, t.border));
            p.text(
                fr.left_center() + Vec2::new(16.0, 0.0),
                Align2::LEFT_CENTER,
                truncate(&footer_msg, if footer_right.chars().count() > 40 { 40 } else { 44 }),
                FontId::proportional(12.0),
                footer_color,
            );
            p.text(
                fr.right_center() - Vec2::new(16.0, 0.0),
                Align2::RIGHT_CENTER,
                footer_right,
                FontId::proportional(12.0),
                t.text_faint,
            );
        });

        // 动作面板（浮在列表右下角）
        let panel_clicked = match self.panel.as_ref() {
            Some(pnl) => {
                let vis = pnl.visible(&self.matcher);
                pnl.draw(ctx, &vis, FOOTER_H + 6.0)
            }
            None => None,
        };
        if let Some(pnl) = self.panel.as_mut() {
            pnl.scroll = false;
        }

        (clicked, hovered, right_clicked, panel_clicked)
    }
}

impl eframe::App for LauncherApp {
    /// 透明背景，配合圆角面板
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 主题（设置窗口打开时由设置窗口按草稿实时预览）
        if self.settings.is_none() {
            theme::sync(ctx, &self.cfg);
            if theme::is_system(&self.cfg) {
                ctx.request_repaint_after(Duration::from_secs(2));
            }
        }
        self.poll_background();
        self.poll_quick_look();

        if self.shared.show.swap(false, Ordering::SeqCst) {
            self.on_show(ctx);
        }
        if self.shared.open_settings.swap(false, Ordering::SeqCst) && self.settings.is_none() {
            self.open_settings(Tab::General);
        }
        if self.settings.is_some() {
            self.update_settings(ctx);
            return;
        }

        self.handle_blur(ctx);
        self.handle_keys(ctx);

        let (clicked, hovered, right_clicked, panel_clicked) = self.draw(ctx);
        self.scroll_to_selected = false;
        if let Some(pos) = panel_clicked {
            self.execute_panel(pos);
        } else if self.panel.is_some() {
            // 动作面板打开时点到列表：关闭面板
            if clicked.is_some() || right_clicked.is_some() {
                self.panel = None;
            }
        } else {
            if let Some(h) = hovered {
                self.selected = h;
            }
            if let Some(r) = right_clicked {
                self.open_panel(r);
            } else if let Some(c) = clicked {
                self.selected = c;
                let cmd = ctx.input(|i| i.modifiers.command);
                self.activate(c, cmd);
            }
        }

        if self.query != self.last_query {
            self.last_query = self.query.clone();
            if !self.query.is_empty() && self.arg_mode.is_none() {
                self.script_output = None;
            }
            self.selected = 0;
            self.confirm = None;
            self.refresh();
            self.scroll_to_selected = true;
            ctx.request_repaint();
        }
    }
}

// ───────────────────────── 工具函数 ─────────────────────────

fn create_hotkey_manager() -> (Option<GlobalHotKeyManager>, Option<String>) {
    match GlobalHotKeyManager::new() {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("无法初始化全局快捷键：{e}"))),
    }
}

fn unregister_hotkeys(manager: &GlobalHotKeyManager, list: &mut Vec<HotKey>) {
    for hk in list.drain(..) {
        let _ = manager.unregister(hk);
    }
}

/// 注册全局快捷键：唤起 + AI / 翻译 / 听写 + 窗口管理（Ctrl+Option+…），返回注册成功的快捷键。
/// 回调在主线程执行；再次调用会替换掉之前的回调。
fn register_hotkeys(
    manager: &GlobalHotKeyManager,
    cfg: &Config,
    custom_keys: &[(String, String, HotAction)],
    shared: Shared,
) -> (Vec<HotKey>, Option<String>) {
    let mut map: HashMap<u32, HotAction> = HashMap::new();
    let mut registered: Vec<HotKey> = Vec::new();
    let mut err = None;

    let main: HotKey = cfg
        .hotkey
        .parse()
        .unwrap_or_else(|_| HotKey::new(Some(HkModifiers::ALT), Code::Space));
    let main_id = main.id();
    match manager.register(main) {
        Ok(()) => {
            map.insert(main_id, HotAction::Toggle);
            registered.push(main);
        }
        Err(e) => err = Some(format!("快捷键 {} 注册失败（可能已被占用）：{e}", cfg.hotkey)),
    }

    // AI 对话 / 翻译选中文本 / 听写
    let extras = [
        (cfg.ai_hotkey.trim(), "AI 对话", HotAction::Query("ai ".into())),
        (cfg.translate_hotkey.trim(), "翻译", HotAction::TranslateSelection),
        (cfg.dictation_hotkey.trim(), "听写", HotAction::Dictate),
        (cfg.ocr_hotkey.trim(), "截图识别文字", HotAction::Screenshot(false)),
        (cfg.ocr_translate_hotkey.trim(), "截图翻译", HotAction::Screenshot(true)),
    ];
    for (spec, label, action) in extras {
        if spec.is_empty() {
            continue;
        }
        match spec.parse::<HotKey>() {
            Ok(hk) => {
                let id = hk.id();
                if manager.register(hk).is_ok() {
                    map.insert(id, action);
                    registered.push(hk);
                } else if err.is_none() {
                    err = Some(format!("{label}快捷键 {spec} 注册失败（可能已被占用），可以在配置中修改"));
                }
            }
            Err(_) => {
                if err.is_none() {
                    err = Some(format!("{label}快捷键 {spec} 格式不对，例如 ctrl+alt+a"));
                }
            }
        }
    }

    if cfg.window_hotkeys {
        let mut failed = 0;
        for info in window::LAYOUTS {
            let Some((code, _)) = info.key else { continue };
            let hk = HotKey::new(Some(HkModifiers::CONTROL | HkModifiers::ALT), code);
            let id = hk.id();
            if manager.register(hk).is_ok() {
                map.insert(id, HotAction::Window(info.layout));
                registered.push(hk);
            } else {
                failed += 1;
            }
        }
        if failed > 0 && err.is_none() {
            err = Some(format!("有 {failed} 个窗口管理快捷键注册失败（可能被其他软件占用）"));
        }
    }

    // 自定义快捷键（应用、命令、快捷链接、片段…）
    let mut failed: Vec<String> = Vec::new();
    for (spec, label, action) in custom_keys {
        match spec.parse::<HotKey>() {
            Ok(hk) => {
                let id = hk.id();
                if map.contains_key(&id) {
                    failed.push(label.clone());
                } else if manager.register(hk).is_ok() {
                    map.insert(id, action.clone());
                    registered.push(hk);
                } else {
                    failed.push(label.clone());
                }
            }
            Err(_) => failed.push(label.clone()),
        }
    }
    if !failed.is_empty() && err.is_none() {
        err = Some(format!("「{}」的快捷键注册失败（格式不对或被其他软件占用）", failed.join("」「")));
    }

    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        if !matches!(ev.state, HotKeyState::Pressed) {
            return;
        }
        match map.get(&ev.id) {
            Some(HotAction::Toggle) => shared.toggle(),
            Some(HotAction::Window(layout)) => {
                let pid = platform::frontmost_pid();
                if pid > 0 && pid != own_pid() {
                    let _ = window::apply(*layout, pid);
                }
            }
            Some(HotAction::Query(q)) => shared.show_with(Some(q.clone())),
            Some(HotAction::TranslateSelection) => shared.translate_selection(),
            Some(HotAction::Dictate) => shared.dictate(),
            Some(HotAction::Screenshot(t)) => shared.screenshot(*t, false),
            Some(HotAction::ToggleApp(path)) => custom::toggle_app(path),
            Some(HotAction::Snippet(tpl)) => {
                if platform::ax_trusted() {
                    snippets::insert(tpl.clone(), Duration::from_millis(60));
                } else {
                    window::open_accessibility_settings();
                }
            }
            Some(HotAction::Quicklink(l)) => {
                let _ = l.open("");
            }
            Some(HotAction::Run(action, title)) => run_hotkey_action(action, title, &shared),
            Some(HotAction::Script(s, r)) => scripts::run_detached(s.clone(), r.clone()),
            None => {}
        }
    }));

    (registered, err)
}

/// 根据「别名与置顶」里设置的快捷键，算出每个快捷键要做什么：(快捷键, 名称, 动作)
fn custom_hotkey_actions(
    cfg: &Config,
    snippet_list: &[Snippet],
    script_list: &[Script],
    runner: &ScriptRunner,
) -> Vec<(String, String, HotAction)> {
    let cmds = commands::all();
    let mut out = Vec::new();
    for c in &cfg.item_custom {
        let spec = c.hotkey.trim();
        if spec.is_empty() {
            continue;
        }
        let id = c.id.as_str();
        let action = if let Some(path) = c.app_path() {
            HotAction::ToggleApp(path)
        } else if let Some(name) = id.strip_prefix("snip:") {
            match snippet_list.iter().find(|s| s.name == name) {
                Some(s) => HotAction::Snippet(s.text.joined()),
                None => continue,
            }
        } else if let Some(name) = id.strip_prefix("link:") {
            match cfg.quicklinks.iter().find(|l| l.name.trim() == name) {
                Some(l) if l.needs_query() => HotAction::Query(format!("{} ", l.prefix())),
                Some(l) => HotAction::Quicklink(l.clone()),
                None => continue,
            }
        } else if let Some(path) = id.strip_prefix("file:") {
            HotAction::Run(Action::Open(PathBuf::from(path)), c.title.clone())
        } else if let Some(path) = id.strip_prefix("script:") {
            match script_list.iter().find(|s| s.path == Path::new(path)) {
                // 不需要参数、不显示输出、不需要确认的：直接在后台运行
                Some(s) if s.args.is_empty() && s.mode != ScriptMode::FullOutput && !s.needs_confirmation => {
                    HotAction::Script(s.clone(), runner.clone())
                }
                Some(s) => HotAction::Query(s.title.clone()),
                None => continue,
            }
        } else if let Some(cand) = cmds.iter().find(|x| x.item.id == id) {
            // 需要二次确认的命令（关机、清空废纸篓…）不直接执行，打开 RayCN
            if cand.item.dangerous {
                HotAction::Query(cand.item.title.clone())
            } else {
                HotAction::Run(cand.item.action.clone(), cand.item.title.clone())
            }
        } else {
            // AI 命令等需要界面的：打开 RayCN 并填入名称
            HotAction::Query(c.title.clone())
        };
        out.push((spec.to_string(), c.title.clone(), action));
    }
    out
}

/// 快捷键直接执行动作（RayCN 窗口不出现）；需要界面的动作打开 RayCN
fn run_hotkey_action(action: &Action, title: &str, shared: &Shared) {
    match action {
        Action::Open(p) => {
            if crate::cloud::is_cloud_path(p) {
                crate::cloud::open_in_background(p.clone(), false)
            } else {
                platform::open_path(p)
            }
        }
        Action::OpenUrl(u) => platform::open_url(u),
        Action::Osascript(s) => platform::osascript(s),
        Action::Exec(p, args) => platform::exec(p, args),
        Action::Window(layout) => {
            let pid = platform::frontmost_pid();
            if pid > 0 && pid != own_pid() {
                let _ = window::apply(*layout, pid);
            }
        }
        Action::Caffeinate(on) => {
            if platform::set_caffeinate(*on).is_ok() {
                platform::notify("RayCN", if *on { "已开启保持唤醒" } else { "已停止保持唤醒" });
            }
        }
        Action::Copy(s) => {
            if platform::copy_text(s) {
                platform::notify("RayCN", "已复制");
            }
        }
        Action::Paste(s) => {
            if platform::copy_text(s) {
                platform::paste_later(Duration::from_millis(60));
            }
        }
        Action::SetQuery(q) => shared.show_with(Some(q.clone())),
        Action::OpenSettings(_) => shared.open_settings(),
        Action::StartDictation => shared.dictate(),
        Action::Screenshot(t) => shared.screenshot(*t, false),
        Action::Rescan => shared.request_rescan(),
        _ => shared.show_with(Some(title.to_string())),
    }
}

/// 动作面板里「用 xx 打开」的浏览器
const BROWSERS: [(&str, &str); 6] = [
    ("Safari", "/Applications/Safari.app"),
    ("Google Chrome", "/Applications/Google Chrome.app"),
    ("Arc", "/Applications/Arc.app"),
    ("Microsoft Edge", "/Applications/Microsoft Edge.app"),
    ("Firefox", "/Applications/Firefox.app"),
    ("Brave Browser", "/Applications/Brave Browser.app"),
];

fn is_app_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()) == Some("app")
}

fn terminal_app(t: &str) -> &'static str {
    if t.to_lowercase().contains("iterm") {
        "iTerm"
    } else {
        "Terminal"
    }
}

fn applescript_path(p: &Path) -> String {
    p.display().to_string().replace('\\', "\\\\").replace('"', "\\\"")
}

fn finder_info_script(p: &Path) -> String {
    let e = applescript_path(p);
    format!("tell application \"Finder\"\n    activate\n    open information window of (POSIX file \"{e}\" as alias)\nend tell")
}

fn finder_trash_script(p: &Path) -> String {
    let e = applescript_path(p);
    format!("tell application \"Finder\" to delete (POSIX file \"{e}\" as alias)")
}

/// 文字识别的结果页
struct OcrView {
    /// 识别任务编号
    id: u64,
    path: PathBuf,
    translate: bool,
    /// 是截图（可以重新截图）
    screenshot: bool,
    no_permission: bool,
    result: Option<Result<OcrResult, String>>,
    started: Instant,
    /// 翻译成什么语言（识别完成后按内容决定）
    target: String,
    copied: bool,
}

/// 自动判断翻译方向：中文 → foreign，其他 → native
fn auto_target(text: &str, native: &str, foreign: &str) -> String {
    let kana_or_hangul = text
        .chars()
        .any(|c| ('\u{3040}'..='\u{30FF}').contains(&c) || ('\u{AC00}'..='\u{D7AF}').contains(&c));
    let han = text.chars().filter(|c| ('\u{4E00}'..='\u{9FFF}').contains(c)).count();
    let latin = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    // 中文为主（汉字比字母的一半还多）就译成外语
    if han > 0 && !kana_or_hangul && han * 2 >= latin / 2 {
        foreign.to_string()
    } else {
        native.to_string()
    }
}

/// 剪贴板里的图片：图片数据先存成 PNG；复制的是图片文件就直接用
fn clipboard_image_for_ocr() -> Result<PathBuf, String> {
    if let Some(p) = platform::pasteboard_files().into_iter().find(|p| ocr::is_image_path(p)) {
        return Ok(p);
    }
    if let Some((w, h, rgba)) = platform::read_image() {
        return ocr::save_rgba(w as u32, h as u32, &rgba);
    }
    Err("剪贴板里没有图片：先复制一张图片，或者用 ⌃⇧⌘4 截图到剪贴板".into())
}

/// 关闭窗口时保留的搜索
struct KeptSearch {
    query: String,
    selected: usize,
    selected_id: Option<String>,
    at: Instant,
}

/// 关闭窗口时值不值得保留：空的、只有前缀（「f 」「ai 」「cb 」）的不保留
fn worth_keeping(q: &str) -> bool {
    let t = q.trim();
    if t.is_empty() {
        return false;
    }
    let only_prefix = q.ends_with(char::is_whitespace) && !t.contains(char::is_whitespace) && t.chars().count() <= 4;
    !only_prefix
}

/// 「30 秒」「5 分钟」「2 小时」
fn ago(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{} 秒", s.max(1))
    } else if s < 3600 {
        format!("{} 分钟", s / 60)
    } else {
        format!("{} 小时", s / 3600)
    }
}

fn hint(title: &str, subtitle: &str, action: Action) -> Item {
    Item::new(format!("hint:{title}"), title, subtitle, Kind::Hint, action).with_badge("?")
}

/// 运行命令前缀：> 或 $（中文输入法下的 》＞ ￥ 也可以）
fn shell_query(raw: &str) -> Option<&str> {
    let mut chars = raw.chars();
    let first = chars.next()?;
    if matches!(first, '>' | '＞' | '》' | '$' | '￥') {
        Some(chars.as_str().trim())
    } else {
        None
    }
}

fn terminal_name(t: &str) -> &'static str {
    if t.to_lowercase().contains("iterm") {
        "iTerm"
    } else {
        "终端"
    }
}

fn history_item(cmd: &str) -> Item {
    Item::new(
        format!("shell:hist:{cmd}"),
        cmd,
        "历史命令 · 回车或 Tab 填入",
        Kind::Shell,
        Action::SetQuery(format!("> {cmd}")),
    )
    .with_badge("历")
}

/// 引用知识库的前缀：kb 问题 / 知识库 问题
const KB_PREFIXES: [&str; 3] = ["kb ", "KB ", "知识库 "];

fn is_kb_query(raw: &str) -> bool {
    KB_PREFIXES.iter().any(|p| raw.starts_with(p))
}

/// 只检索知识库：kbs 关键词 / 搜知识库 关键词
fn kb_search_query(raw: &str) -> Option<&str> {
    for prefix in ["kbs ", "KBS ", "搜知识库 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// 一条知识库资料：回车用 Obsidian 打开（不在 Obsidian 库里就用默认程序打开）
fn kb_source_item(id: &str, n: usize, src: &kb::Source) -> Item {
    let snippet: String = src
        .text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with('|') && !l.starts_with("---"))
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(90)
        .collect();
    let obsidian = Path::new("/Applications/Obsidian.app").exists();
    let action = match src.obsidian_url() {
        Some(u) if obsidian => Action::OpenUrl(u),
        _ => Action::Open(src.path.clone()),
    };
    Item::new(id.to_string(), format!("[{n}] {}", src.label()), format!("{} · {}", src.rel, snippet), Kind::File, action).with_badge("库")
}

/// AI 对话前缀：ai 问题 / 问 问题 / ? 问题；kb 问题 = 引用知识库
fn ai_query(raw: &str) -> Option<&str> {
    if let Some(p) = KB_PREFIXES.iter().find(|p| raw.starts_with(**p)) {
        return Some(raw[p.len()..].trim());
    }
    for prefix in ["ai ", "AI ", "Ai ", "问 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    let mut chars = raw.chars();
    match chars.next()? {
        '?' | '？' => Some(chars.as_str().trim()),
        _ => None,
    }
}

/// 翻译前缀：fy 文字 / tr 文字 / 翻译 文字
fn translate_query(raw: &str) -> Option<&str> {
    for prefix in ["fy ", "tr ", "翻译 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// 听写：dt
fn dictation_query(raw: &str) -> bool {
    raw.starts_with("dt ") || raw.starts_with("听写 ")
}

const LANGS: &[(&[&str], &str)] = &[
    (&["en", "英", "英文", "英语"], "英语"),
    (&["zh", "cn", "中", "中文", "汉语"], "简体中文"),
    (&["tw", "繁", "繁体", "繁体中文"], "繁体中文"),
    (&["ja", "jp", "日", "日语", "日文"], "日语"),
    (&["ko", "kr", "韩", "韩语", "韩文"], "韩语"),
    (&["fr", "法", "法语"], "法语"),
    (&["de", "德", "德语"], "德语"),
    (&["es", "西", "西班牙语"], "西班牙语"),
    (&["ru", "俄", "俄语"], "俄语"),
];

/// 解析目标语言：开头是语言代码就用它，否则自动判断（含中文 → foreign，其他 → native）
fn parse_translate<'a>(input: &'a str, native: &str, foreign: &str) -> (String, &'a str) {
    if let Some((first, rest)) = input.split_once(char::is_whitespace) {
        let lower = first.to_lowercase();
        if let Some((_, lang)) = LANGS.iter().find(|(keys, _)| keys.contains(&lower.as_str())) {
            if !rest.trim().is_empty() {
                return (lang.to_string(), rest.trim());
            }
        }
    }
    let has_kana_or_hangul = input
        .chars()
        .any(|c| ('\u{3040}'..='\u{30FF}').contains(&c) || ('\u{AC00}'..='\u{D7AF}').contains(&c));
    let has_han = input.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    let target = if has_han && !has_kana_or_hangul { foreign } else { native };
    (target.to_string(), input)
}

fn trans_key(target: &str, text: &str) -> String {
    format!("{target}\u{1}{text}")
}

fn nonempty(s: &str) -> String {
    if s.is_empty() {
        " ".to_string()
    } else {
        s.to_string()
    }
}

fn hk_hint(spec: &str) -> String {
    let s = spec.trim();
    if s.is_empty() {
        String::new()
    } else {
        format!("；快捷键 {s}")
    }
}

fn clip_options(cfg: &Config) -> ClipOptions {
    ClipOptions {
        max: cfg.clipboard_max,
        images: cfg.clipboard_images,
        files: cfg.clipboard_files,
    }
}

/// Emoji 前缀：em 关键词 / emoji 关键词 / 表情 关键词
fn emoji_query(raw: &str) -> Option<&str> {
    if raw.trim() == "表情" || raw.trim() == "emoji" {
        return Some("");
    }
    for prefix in ["em ", "emoji ", "表情 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// 退出应用前缀：quit 关键词 / kill 关键词 / 退出 关键词
fn quit_query(raw: &str) -> Option<&str> {
    for prefix in ["quit ", "kill ", "退出 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// 「音量 50」「vol 50」「volume 50%」 -> 50
fn volume_query(q: &str) -> Option<u32> {
    let lower = q.trim().to_lowercase();
    for prefix in ["音量", "volume", "vol"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let n: u32 = rest.trim().trim_end_matches('%').trim().parse().ok()?;
            return (n <= 100).then_some(n);
        }
    }
    None
}

/// 文本片段前缀：sn 关键词 / 片段 关键词
fn snippet_query(raw: &str) -> Option<&str> {
    if raw.trim() == "片段" {
        return Some("");
    }
    for prefix in ["sn ", "片段 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// "邮件 模板 ;mail" -> ("邮件 模板", ";mail")
fn split_name_keyword(s: &str) -> (String, String) {
    if let Some((name, last)) = s.rsplit_once(char::is_whitespace) {
        let last = last.trim();
        if last.starts_with([';', '；', '/', '\\', '!', ',', '.']) && last.chars().count() >= 2 && !name.trim().is_empty() {
            return (name.trim().to_string(), last.replace('；', ";"));
        }
    }
    (s.to_string(), String::new())
}

fn snippet_item(i: usize, s: &Snippet) -> Item {
    let preview = snippets::preview(&s.text.joined());
    let sub = if s.keyword.is_empty() {
        preview
    } else {
        format!("{} · {}", s.keyword, preview)
    };
    Item::new(format!("snip:{}", s.name), s.name.clone(), sub, Kind::Snippet, Action::InsertSnippet(i)).with_badge("片")
}

fn clip_query(raw: &str) -> Option<&str> {
    if raw.trim() == "cb" || raw.trim() == "剪贴板" {
        return Some("");
    }
    for prefix in ["cb ", "剪贴板 "] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// 文件搜索前缀：f / 找 / 文件 / file（文件名），fc / 内容（文件内容）
fn file_query(raw: &str) -> Option<(FileMode, &str)> {
    const PREFIXES: [(&str, FileMode); 7] = [
        ("fc ", FileMode::Content),
        ("内容 ", FileMode::Content),
        ("f ", FileMode::Name),
        ("F ", FileMode::Name),
        ("找 ", FileMode::Name),
        ("文件 ", FileMode::Name),
        ("file ", FileMode::Name),
    ];
    for (prefix, mode) in PREFIXES {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Some((mode, rest.trim()));
        }
    }
    None
}

fn index_options(cfg: &Config) -> file_index::IndexOptions {
    file_index::IndexOptions {
        cross_mounts: cfg.file_cross_mounts,
        auto_network: cfg.file_auto_network,
        network_rescan_mins: cfg.file_network_rescan_mins,
    }
}

/// 直接扫描的根目录（配置为空时 = 个人文件夹）
fn file_roots(cfg: &Config) -> Vec<PathBuf> {
    let home = dirs::home_dir();
    let mut roots: Vec<PathBuf> = cfg
        .file_roots
        .iter()
        .filter_map(|r| {
            let r = r.trim();
            if r.is_empty() {
                None
            } else if r == "~" {
                home.clone()
            } else if let Some(rest) = r.strip_prefix("~/") {
                home.as_ref().map(|h| h.join(rest))
            } else {
                Some(PathBuf::from(r))
            }
        })
        .collect();
    if roots.is_empty() {
        roots.extend(home);
    }
    roots
}

fn file_item(hit: FileHit, now: u64, thumbs: bool) -> Item {
    let p = hit.path;
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.display().to_string());
    let parent = p.parent().map(pretty_path).unwrap_or_default();
    let is_app = p.extension().and_then(|e| e.to_str()) == Some("app");
    let badge = if is_app {
        "应".to_string()
    } else if hit.is_dir {
        "夹".to_string()
    } else {
        p.extension()
            .map(|e| e.to_string_lossy().chars().take(3).collect::<String>().to_uppercase())
            .unwrap_or_else(|| "文".to_string())
    };
    let subtitle = if hit.is_dir {
        format!("{} · {}", files::ago(now, hit.mtime), parent)
    } else {
        format!("{} · {} · {}", files::ago(now, hit.mtime), files::human_size(hit.size), parent)
    };
    // lazydrive 网盘里的文件：标出状态；没下载的不生成缩略图（生成缩略图要读文件内容，会触发下载）
    let cloud = crate::cloud::state_of(&p);
    let subtitle = match cloud {
        Some(c) => format!("{} · {subtitle}", crate::cloud::state_label(c)),
        None => subtitle,
    };
    let thumbs = thumbs && !matches!(cloud, Some('o'));
    // 应用显示图标；普通文件显示缩略图；文件夹用文字徽标
    let icon = if is_app || (thumbs && !hit.is_dir) { Some(p.clone()) } else { None };
    let mut item = Item::new(format!("file:{}", p.display()), name, subtitle, Kind::File, Action::Open(p)).with_badge(badge);
    item.icon = icon;
    item
}

/// lazydrive 网盘：某个文件的历史版本列表（lzv 相对路径）
fn cloud_version_items(rel: &str, ctx: &egui::Context) -> Vec<Item> {
    use crate::cloud::{Op, Versions};
    if rel.is_empty() {
        return vec![hint(
            "输入文件路径，例如：lzv 工作/报告.docx",
            "也可以在文件搜索结果上按 Cmd+K，选「历史版本…」",
            Action::Nothing,
        )];
    }
    match crate::cloud::versions(rel, ctx) {
        Versions::Loading => vec![hint("正在读取历史版本…", rel, Action::Nothing)],
        Versions::Failed(e) => vec![hint(&format!("读取历史版本失败：{e}"), rel, Action::Nothing)],
        Versions::Ready(list) if list.is_empty() => {
            vec![hint("这个文件还没有历史版本", "每次覆盖保存之前，旧内容会自动存成一个版本", Action::Nothing)]
        }
        Versions::Ready(list) => list
            .into_iter()
            .map(|v| {
                let title = if v.deleted { format!("{} · 删除前的内容", v.time_text) } else { v.time_text.clone() };
                Item::new(
                    format!("cloudver:{rel}:{}", v.name),
                    title,
                    format!("{} · {rel}", files::human_size(v.size)),
                    Kind::File,
                    Action::Cloud(Op::Restore { rel: rel.to_string(), version: v.name.clone(), as_copy: false }),
                )
                .with_badge("版")
            })
            .collect(),
    }
}

/// 把家目录替换为 ~
fn pretty_path(p: &Path) -> String {
    let s = p.display().to_string();
    if let Some(home) = dirs::home_dir() {
        let h = home.display().to_string();
        if let Some(rest) = s.strip_prefix(&h) {
            return format!("~{rest}");
        }
    }
    s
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

fn paint_row(
    ui: &egui::Ui,
    rect: egui::Rect,
    item: &Item,
    idx: usize,
    selected: bool,
    confirming: bool,
    icon: Option<&egui::TextureHandle>,
) {
    let t = theme::get();
    let p = ui.painter();

    // 命令输出：紧凑的单行等宽文字
    if item.compact {
        let r = rect.shrink2(Vec2::new(8.0, 0.0));
        if selected {
            p.rect_filled(r, 4.0, t.selection);
        }
        // 命令输出用等宽字体，AI 回答等用普通字体（已经按窗口宽度折行）
        let (font, max_w) = if item.kind == Kind::Shell {
            (FontId::monospace(12.5), 120)
        } else {
            (FontId::proportional(13.5), 240)
        };
        let color = if item.highlight { t.accent } else { t.text };
        p.text(
            egui::pos2(r.left() + 18.0, r.center().y),
            Align2::LEFT_CENTER,
            truncate(&item.title, max_w),
            font,
            color,
        );
        return;
    }

    let r = rect.shrink2(Vec2::new(8.0, 2.0));
    if selected {
        p.rect_filled(r, 8.0, t.selection);
    }

    // 左侧：应用图标 / 窗口布局示意图 / 彩色文字徽标
    let badge_c = egui::pos2(r.left() + 26.0, r.center().y);
    let badge_rect = egui::Rect::from_center_size(badge_c, Vec2::splat(30.0));
    if let Some(tex) = icon {
        // 按比例缩放（剪贴板图片不一定是正方形）
        let sz = tex.size_vec2();
        let scale = 34.0 / sz.x.max(sz.y).max(1.0);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        p.image(tex.id(), egui::Rect::from_center_size(badge_c, sz * scale), uv, Color32::WHITE);
    } else if item.kind == Kind::Emoji {
        p.rect_filled(badge_rect, 7.0, item.kind.color());
        p.text(badge_c, Align2::CENTER_CENTER, &item.badge, FontId::proportional(20.0), Color32::WHITE);
    } else if let Action::Window(layout) = &item.action {
        p.rect_filled(badge_rect, 7.0, item.kind.color());
        let screen = badge_rect.shrink(6.0);
        p.rect_stroke(screen, 2.0, Stroke::new(1.2_f32, Color32::from_white_alpha(200)));
        let (ux, uy, uw, uh) = layout.unit_rect();
        let sub = egui::Rect::from_min_size(
            screen.min + Vec2::new(ux as f32 * screen.width(), uy as f32 * screen.height()),
            Vec2::new(uw as f32 * screen.width(), uh as f32 * screen.height()),
        );
        p.rect_filled(sub.shrink(1.5), 1.0, Color32::WHITE);
    } else {
        p.rect_filled(badge_rect, 7.0, item.kind.color());
        let badge_size = if item.badge.chars().count() > 1 { 10.5 } else { 15.0 };
        p.text(badge_c, Align2::CENTER_CENTER, &item.badge, FontId::proportional(badge_size), Color32::WHITE);
    }

    // 标题 + 副标题
    let tx = r.left() + 54.0;
    p.text(
        egui::pos2(tx, r.center().y - 9.0),
        Align2::LEFT_CENTER,
        truncate(&item.title, 60),
        FontId::proportional(15.0),
        t.text,
    );
    let (sub, sub_color) = if confirming {
        ("！再按一次回车确认执行".to_string(), t.warning)
    } else {
        (truncate(&item.subtitle, 84), t.text_dim)
    };
    p.text(
        egui::pos2(tx, r.center().y + 10.0),
        Align2::LEFT_CENTER,
        sub,
        FontId::proportional(11.5),
        sub_color,
    );

    // 右侧：类型 + 快捷键
    let right = if idx < 9 {
        format!("{}  Cmd+{}", item.kind.label(), idx + 1)
    } else {
        item.kind.label().to_string()
    };
    p.text(
        egui::pos2(r.right() - 14.0, r.center().y),
        Align2::RIGHT_CENTER,
        right,
        FontId::proportional(12.0),
        t.text_faint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_direction() {
        assert_eq!(auto_target("今天天气不错", "简体中文", "英语"), "英语");
        assert_eq!(auto_target("Hello world, this is a test", "简体中文", "英语"), "简体中文");
        assert_eq!(auto_target("こんにちは世界", "简体中文", "英语"), "简体中文");
        // 英文为主、夹着两个汉字
        assert_eq!(auto_target("Install the agent on each server 服务", "简体中文", "英语"), "简体中文");
    }

    /// 连真实的 lazydrive 守护进程测 RayCN 这一侧：读元数据搜索、状态显示、保持离线 / 释放、历史版本列表和恢复、
    /// 不挂载时打开。由 lazydrive/server/e2e-raycn.sh 启动守护进程后运行：
    ///   RAYCN_LIVE=1 RAYCN_LIVE_MP=<挂载点> LAZYDRIVE_HOME=<目录> cargo test --bin raycast-cn lazydrive_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn lazydrive_live() {
        use crate::cloud::{self, Op};
        use serde_json::json;
        if std::env::var("RAYCN_LIVE").ok().as_deref() != Some("1") {
            eprintln!("没有设置 RAYCN_LIVE=1，跳过");
            return;
        }
        let want_mp = PathBuf::from(std::env::var("RAYCN_LIVE_MP").expect("RAYCN_LIVE_MP"));
        let mut fails = 0usize;
        let mut passes = 0usize;
        let mut check = |ok: bool, what: &str, detail: String| {
            if ok {
                passes += 1;
                eprintln!("  ✅ {what}");
            } else {
                fails += 1;
                eprintln!("  ❌ {what}：{detail}");
            }
        };
        /// 每 0.3 秒试一次，成功时返回用了几秒，超时返回 -1
        fn wait(secs: u64, mut f: Box<dyn FnMut() -> bool + '_>) -> f64 {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(secs) {
                if f() {
                    return t0.elapsed().as_secs_f64();
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            -1.0
        }
        let call = |req: serde_json::Value| cloud::call(req, Duration::from_secs(120));
        let rel = "工作/季度报告.docx";
        let ctx = egui::Context::default();

        eprintln!("\n== 1. 读 lazydrive 导出的元数据 ==");
        cloud::reload_now();
        let mp = cloud::mountpoint();
        check(mp.as_deref() == Some(want_mp.as_path()), "index.tsv 里的挂载点", format!("{mp:?}"));
        let mp = want_mp.clone();
        let file = mp.join(rel);
        check(cloud::is_mounted(), "识别出挂载着", String::new());
        check(cloud::is_cloud_path(&file), "挂载点下的路径算云端文件", String::new());
        check(!cloud::is_cloud_path(Path::new("/tmp/x.txt")), "挂载点外的路径不算", String::new());
        check(cloud::rel_of(&file).as_deref() == Some(rel), "挂载点路径 → 相对路径", format!("{:?}", cloud::rel_of(&file)));

        eprintln!("\n== 2. 搜索（cloud::search）==");
        let names = |q: &str| -> Vec<String> {
            let (hits, _) = cloud::search(&FileQuery::parse(q), 1000);
            let mut v: Vec<String> = hits.iter().filter_map(|h| h.path.strip_prefix(&mp).ok().map(|p| p.to_string_lossy().to_string())).collect();
            v.sort();
            v
        };
        for (q, want) in [
            ("报告", vec!["工作/季度报告.docx"]),
            ("jdbg", vec!["工作/季度报告.docx"]),
            ("jidubaogao", vec!["工作/季度报告.docx"]),
            (".xlsx", vec!["工作/预算.xlsx"]),
            ("#图片", vec!["照片/旅行.jpg"]),
            ("工作 预算", vec!["工作/预算.xlsx"]),
            ("不存在的名字", vec![]),
        ] {
            let got = names(q);
            eprintln!("    搜索 {q:?} → {got:?}");
            check(got == want, &format!("搜索 {q:?}"), format!("期望 {want:?}"));
        }

        eprintln!("\n== 3. 搜索（FileSearcher：RayCN 实际用的文件搜索流程）==");
        for (mode, label) in [(FileMode::Quick, "主搜索（Quick）"), (FileMode::Name, "f 文件名搜索（Name）")] {
            let mut fsr = FileSearcher::new(vec![], false, FileIndex::new());
            fsr.search("季度报告", mode, &ctx);
            let mut got: Option<Vec<PathBuf>> = None;
            let t = wait(30, Box::new(|| match fsr.results_for("季度报告", mode) {
                Some(s) if s.done => {
                    got = Some(s.hits.iter().map(|h| h.path.clone()).collect());
                    true
                }
                _ => false,
            }));
            let got = got.unwrap_or_default();
            check(got.contains(&file), &format!("{label} 找到云端文件（{t:.1} 秒）"), format!("结果 {got:?}"));
        }

        eprintln!("\n== 4. 结果的显示（file_item）==");
        let hit_of = |q: &str| cloud::search(&FileQuery::parse(q), 10).0.into_iter().find(|h| h.path == file);
        let show = |q: &str| -> Option<Item> { hit_of(q).map(|h| file_item(h, clipboard::now(), true)) };
        check(cloud::state_of(&file) == Some('o'), "初始状态是仅在线", format!("{:?}", cloud::state_of(&file)));
        match show("报告") {
            Some(it) => {
                eprintln!("    标题 {:?}，副标题 {:?}，图标 {:?}", it.title, it.subtitle, it.icon);
                check(it.subtitle.starts_with("☁️ 仅在线"), "副标题标出 ☁️ 仅在线", it.subtitle.clone());
                check(it.icon.is_none(), "仅在线的文件不生成缩略图", format!("{:?}", it.icon));
                check(matches!(&it.action, Action::Open(p) if *p == file), "回车动作是打开挂载点下的路径", format!("{:?}", it.action));
            }
            None => check(false, "生成结果项", "搜不到".into()),
        }

        eprintln!("\n== 5. 读一次文件后变成已下载 ==");
        let content = std::fs::read_to_string(&file).unwrap_or_else(|e| format!("读取失败：{e}"));
        check(content == "第一版", "从挂载点读文件", content.clone());
        let t = wait(20, Box::new(|| {
            cloud::reload_now();
            cloud::state_of(&file) == Some('c')
        }));
        check(t >= 0.0, &format!("状态变成 💾 已下载（{t:.1} 秒）"), format!("{:?}", cloud::state_of(&file)));
        if let Some(it) = show("报告") {
            eprintln!("    副标题 {:?}，图标 {:?}", it.subtitle, it.icon);
            check(it.subtitle.starts_with("💾 已下载"), "副标题标出 💾 已下载", it.subtitle.clone());
            check(it.icon.is_some(), "已下载的文件可以生成缩略图", String::new());
        }

        eprintln!("\n== 6. 保持离线 / 取消 / 释放本地空间（动作菜单发给守护进程的请求）==");
        let r = call(Op::Pin(rel.into()).request());
        check(r.is_ok(), "保持离线", format!("{r:?}"));
        let t = wait(20, Box::new(|| {
            cloud::reload_now();
            cloud::state_of(&file) == Some('p')
        }));
        check(t >= 0.0, &format!("状态变成 📌 保持离线（{t:.1} 秒）"), format!("{:?}", cloud::state_of(&file)));
        if let Some(it) = show("报告") {
            check(it.subtitle.starts_with("📌 保持离线"), "副标题标出 📌 保持离线", it.subtitle.clone());
        }
        let r = call(Op::Unpin(rel.into()).request());
        check(r.is_ok(), "取消保持离线", format!("{r:?}"));
        let r = call(Op::Evict(rel.into()).request());
        eprintln!("    释放的回复：{r:?}");
        check(r.as_ref().map(|v| v["freed"].as_u64().unwrap_or(0) > 0).unwrap_or(false), "释放本地空间", format!("{r:?}"));
        let t = wait(20, Box::new(|| {
            cloud::reload_now();
            cloud::state_of(&file) == Some('o')
        }));
        check(t >= 0.0, &format!("状态变回 ☁️ 仅在线（{t:.1} 秒）"), format!("{:?}", cloud::state_of(&file)));

        eprintln!("\n== 7. 历史版本 ==");
        let r = call(json!({"cmd": "versions", "path": rel}));
        check(r.as_ref().map(|v| v.as_array().map(|a| a.is_empty()).unwrap_or(false)).unwrap_or(false), "改之前没有历史版本", format!("{r:?}"));
        let w = std::fs::write(&file, "第二版");
        check(w.is_ok(), "在挂载点里改文件", format!("{w:?}"));
        let t = wait(30, Box::new(|| {
            call(json!({"cmd": "versions", "path": rel})).map(|v| v.as_array().map(|a| a.len()).unwrap_or(0) == 1).unwrap_or(false)
        }));
        check(t >= 0.0, &format!("上传后出现 1 个历史版本（{t:.1} 秒）"), String::new());
        let first = cloud_version_items(rel, &ctx);
        eprintln!("    第一次：{:?}", first.iter().map(|i| i.title.clone()).collect::<Vec<_>>());
        check(first.len() == 1 && first[0].title.contains("正在读取"), "lzv 列表先显示正在读取", String::new());
        let t = wait(30, Box::new(|| cloud::take_versions_dirty()));
        check(t >= 0.0, &format!("读完后通知界面刷新（{t:.1} 秒）"), String::new());
        let items = cloud_version_items(rel, &ctx);
        for it in &items {
            eprintln!("    版本项：标题 {:?}，副标题 {:?}，徽标 {:?}，动作 {:?}", it.title, it.subtitle, it.badge, it.action);
        }
        let version = items.iter().find_map(|it| match &it.action {
            Action::Cloud(Op::Restore { version, as_copy: false, .. }) => Some(version.clone()),
            _ => None,
        });
        check(items.len() == 1 && version.is_some(), "lzv 列表有 1 个可以恢复的版本", format!("{} 项", items.len()));
        check(items.first().map(|i| i.badge == "版").unwrap_or(false), "版本项的徽标是“版”", String::new());
        let version = version.unwrap_or_default();
        let alt = Op::Restore { rel: rel.into(), version: version.clone(), as_copy: false }.alt();
        check(alt == Op::Restore { rel: rel.into(), version: version.clone(), as_copy: true }, "Cmd+回车 = 恢复成副本", format!("{alt:?}"));

        eprintln!("\n== 8. 恢复成副本 ==");
        let r = call(Op::Restore { rel: rel.into(), version: version.clone(), as_copy: true }.request());
        eprintln!("    回复：{r:?}");
        let copy = r.as_ref().ok().and_then(|v| v["restored"].as_str().map(|s| s.to_string())).unwrap_or_default();
        check(copy.starts_with("工作/季度报告 (恢复 ") && copy.ends_with(").docx"), "副本的名字", copy.clone());
        let t = wait(20, Box::new(|| {
            cloud::reload_now();
            names("季度报告 恢复").len() == 1
        }));
        check(t >= 0.0, &format!("搜索能找到副本（{t:.1} 秒）"), format!("{:?}", names("恢复")));
        let c2 = std::fs::read_to_string(mp.join(&copy)).unwrap_or_else(|e| format!("读取失败：{e}"));
        check(c2 == "第一版", "副本的内容是旧版本", c2);

        eprintln!("\n== 9. 覆盖恢复 ==");
        let r = call(Op::Restore { rel: rel.into(), version: version.clone(), as_copy: false }.request());
        check(r.is_ok(), "覆盖恢复", format!("{r:?}"));
        let t = wait(20, Box::new(|| std::fs::read_to_string(&file).map(|s| s == "第一版").unwrap_or(false)));
        check(t >= 0.0, &format!("挂载点里读到恢复后的内容（{t:.1} 秒）"), std::fs::read_to_string(&file).unwrap_or_default());
        let n = call(json!({"cmd": "versions", "path": rel})).map(|v| v.as_array().map(|a| a.len()).unwrap_or(0)).unwrap_or(0);
        check(n == 2, "覆盖前的“第二版”也存成了历史版本（共 2 个）", format!("{n} 个"));

        eprintln!("\n== 10. 不挂载时打开（下载到缓存）==");
        let r = call(json!({"cmd": "umount"}));
        check(r.is_ok(), "卸载", format!("{r:?}"));
        let t = wait(20, Box::new(|| !cloud::is_mounted()));
        check(t >= 0.0, &format!("识别出没挂载（{t:.1} 秒）"), String::new());
        let r = call(json!({"cmd": "open", "path": rel}));
        eprintln!("    回复：{r:?}");
        let local = r.as_ref().ok().and_then(|v| v["local_path"].as_str().map(PathBuf::from)).unwrap_or_default();
        check(!local.starts_with(&mp) && local.file_name().map(|n| n == "季度报告.docx").unwrap_or(false), "打开的是缓存里的文件", local.display().to_string());
        let c3 = std::fs::read_to_string(&local).unwrap_or_else(|e| format!("读取失败：{e}"));
        check(c3 == "第一版", "缓存文件的内容", c3);
        cloud::reload_now();
        // 第 8 步恢复出来的副本名字里也有"报告"，所以这里应该是 2 个
        let got = names("报告");
        check(
            got == vec!["工作/季度报告 (恢复 ".to_string() + &copy["工作/季度报告 (恢复 ".len()..], "工作/季度报告.docx".to_string()],
            "没挂载时照样能搜到（原文件 + 恢复出来的副本）",
            format!("{got:?}"),
        );
        let r = call(json!({"cmd": "mount"}));
        check(r.is_ok(), "重新挂载", format!("{r:?}"));
        let t = wait(20, Box::new(|| cloud::is_mounted()));
        check(t >= 0.0, &format!("识别出又挂上了（{t:.1} 秒）"), String::new());

        eprintln!("\n================ RayCN 集成：通过 {passes} 项，失败 {fails} 项 ================");
        assert_eq!(fails, 0, "有 {fails} 项失败");
    }

    #[test]
    fn keeping_search() {
        assert!(worth_keeping("微信"));
        assert!(worth_keeping("f 报告 .pdf"));
        assert!(worth_keeping("ai 怎么配置代理"));
        assert!(!worth_keeping(""));
        assert!(!worth_keeping("   "));
        assert!(!worth_keeping("f "));
        assert!(!worth_keeping("ai "));
        assert!(!worth_keeping("kbs "));
        assert_eq!(ago(Duration::from_secs(0)), "1 秒");
        assert_eq!(ago(Duration::from_secs(125)), "2 分钟");
        assert_eq!(ago(Duration::from_secs(7300)), "2 小时");
    }
}
