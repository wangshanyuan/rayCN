use std::path::PathBuf;

use eframe::egui::Color32;

use crate::window::Layout as WinLayout;

/// 结果类型
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    App,
    Command,
    Calc,
    Web,
    File,
    Clip,
    Window,
    Shell,
    Snippet,
    Ai,
    Translate,
    Dictation,
    Emoji,
    Link,
    Script,
    Hint,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::App => "应用",
            Kind::Command => "命令",
            Kind::Calc => "计算",
            Kind::Web => "网页",
            Kind::File => "文件",
            Kind::Clip => "剪贴板",
            Kind::Window => "窗口",
            Kind::Shell => "终端",
            Kind::Snippet => "片段",
            Kind::Ai => "AI",
            Kind::Translate => "翻译",
            Kind::Dictation => "听写",
            Kind::Emoji => "表情",
            Kind::Link => "链接",
            Kind::Script => "脚本",
            Kind::Hint => "提示",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Kind::App => Color32::from_rgb(64, 120, 242),
            Kind::Command => Color32::from_rgb(232, 96, 64),
            Kind::Calc => Color32::from_rgb(52, 168, 83),
            Kind::Web => Color32::from_rgb(140, 92, 230),
            Kind::File => Color32::from_rgb(222, 152, 38),
            Kind::Clip => Color32::from_rgb(20, 160, 170),
            Kind::Window => Color32::from_rgb(70, 90, 120),
            Kind::Shell => Color32::from_rgb(200, 72, 130),
            Kind::Snippet => Color32::from_rgb(96, 150, 60),
            Kind::Ai => Color32::from_rgb(16, 150, 120),
            Kind::Translate => Color32::from_rgb(30, 130, 210),
            Kind::Dictation => Color32::from_rgb(220, 80, 80),
            Kind::Emoji => Color32::from_rgb(58, 58, 66),
            Kind::Link => Color32::from_rgb(40, 140, 200),
            Kind::Script => Color32::from_rgb(120, 100, 200),
            Kind::Hint => Color32::from_rgb(88, 88, 100),
        }
    }
}

/// 选中某条结果后执行的动作
#[derive(Clone, Debug)]
pub enum Action {
    /// 用默认程序打开（应用 / 文件 / 文件夹）
    Open(PathBuf),
    OpenUrl(String),
    /// 打开快捷链接（cfg.quicklinks 中的序号, 输入的内容）
    OpenQuicklink(usize, String),
    /// 运行脚本命令（scripts.list 中的序号；Cmd+回车 = 在终端中运行）
    RunScript(usize),
    /// 脚本参数输入：回车（下一个参数 / 运行）
    ScriptArgEnter,
    /// 脚本参数输入：选择下拉选项
    ScriptArgChoose(String),
    /// 复制文本到剪贴板
    Copy(String),
    /// 复制并粘贴到前一个应用
    Paste(String),
    /// 剪贴板历史：写回剪贴板并粘贴（Cmd+回车 = 仅复制）
    PasteClip(crate::clipboard::ClipEntry),
    /// 删除一条剪贴板记录
    DeleteClip(crate::clipboard::ClipEntry),
    /// 退出应用（进程号, 名称；Cmd+回车 = 强制退出）
    QuitApp(i32, String),
    /// 保持唤醒 开 / 关
    Caffeinate(bool),
    ClearClipboard,
    /// 调整前一个应用的窗口
    Window(WinLayout),
    /// 插入文本片段（片段在列表中的序号；Cmd+回车 = 仅复制）
    InsertSnippet(usize),
    /// 用当前剪贴板文本新建片段（名称, 关键词）
    AddSnippet(String, String),
    /// 问 AI（显示的问题, 发送的内容, 是否新对话）
    AskAi(String, String, bool),
    /// 先检索本地知识库再问 AI（问题, 是否新对话）
    AskKb(String, bool),
    RetryAi,
    StopAi,
    NewAiChat,
    /// 执行 AI 命令（ai_commands 中的序号）
    AiCommand(usize),
    /// 翻译（原文, 目标语言）
    Translate(String, String),
    StartDictation,
    StopDictation,
    /// 框选屏幕区域识别文字（true = 识别后翻译）
    Screenshot(bool),
    /// 识别图片里的文字（图片, 是否翻译）
    OcrImage(PathBuf, bool),
    /// 识别剪贴板里的图片（是否翻译）
    OcrClipboard(bool),
    /// 把当前识别结果翻译出来
    OcrTranslate,
    /// 在前一个应用里启动 macOS 自带的听写
    SystemDictation,
    /// 打开设置窗口（指定页面）
    OpenSettings(crate::settings::Tab),
    /// 在 RayCN 里运行命令并显示输出（Cmd+回车 = 在终端中运行）
    RunShell(String),
    /// 在终端中运行命令
    RunInTerminal(String),
    /// 停止正在运行的命令
    StopShell,
    /// 执行 AppleScript
    Osascript(String),
    /// 执行外部命令
    Exec(String, Vec<String>),
    /// 修改搜索框内容（用于提示项）
    SetQuery(String),
    /// lazydrive 网盘：保持离线 / 释放空间 / 恢复历史版本（Cmd+回车 = 恢复成副本）
    Cloud(crate::cloud::Op),
    Rescan,
    Quit,
    Nothing,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: Kind,
    pub action: Action,
    pub badge: String,
    /// 有图标时显示应用图标（.app 路径）
    pub icon: Option<PathBuf>,
    /// 危险操作（关机、清空废纸篓等）需要二次回车确认
    pub dangerous: bool,
    /// 紧凑的单行显示（命令输出、AI 回答等）
    pub compact: bool,
    /// 高亮显示（对话里的问题）
    pub highlight: bool,
}

impl Item {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        kind: Kind,
        action: Action,
    ) -> Self {
        let title = title.into();
        let badge = title
            .chars()
            .find(|c| !c.is_whitespace())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        Self {
            id: id.into(),
            title,
            subtitle: subtitle.into(),
            kind,
            action,
            badge,
            icon: None,
            dangerous: false,
            compact: false,
            highlight: false,
        }
    }

    pub fn with_badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = badge.into();
        self
    }

    pub fn with_icon(mut self, app: PathBuf) -> Self {
        self.icon = Some(app);
        self
    }

    pub fn dangerous(mut self) -> Self {
        self.dangerous = true;
        self
    }

    pub fn as_compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn highlighted(mut self) -> Self {
        self.highlight = true;
        self
    }
}

/// 可被搜索的候选项（应用、系统命令），附带预先计算好的搜索关键字
#[derive(Clone, Debug)]
pub struct Candidate {
    pub item: Item,
    pub keys: Vec<String>,
}
