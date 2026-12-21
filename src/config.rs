use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ai::{self, AiCommand, AiProvider};
use crate::custom::{self, ItemCustom, Quicklink};

/// 配置文件：~/Library/Application Support/raycast-cn/config.json
/// 缺少的字段自动使用默认值，所以旧配置文件可以直接继续用
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 全局快捷键，例如 "alt+space"、"cmd+space"、"ctrl+alt+space"
    pub hotkey: String,
    /// 主题：内置主题的 id（见 theme.rs），"system" = 跟随系统深浅色
    pub theme: String,
    /// 跟随系统时，浅色外观用的主题
    pub theme_light: String,
    /// 跟随系统时，深色外观用的主题
    pub theme_dark: String,
    /// 强调色，例如 "#3B82F6"；留空 = 主题自带的强调色
    pub accent_color: String,
    /// 设置窗口等的字号缩放（0.92 / 1.0 / 1.1 / 1.22）
    pub font_scale: f32,
    /// 主窗口背景不透明度（0.8 ~ 1.0）
    pub window_opacity: f32,
    /// 窗口失去焦点时自动隐藏
    pub hide_on_blur: bool,
    /// 关闭窗口后保留搜索内容多少秒：这段时间内再打开会恢复上次的输入和结果；0 = 不保留，KEEP_FOREVER = 一直保留
    pub keep_search_secs: u64,
    pub width: f32,
    pub height: f32,
    /// 最多显示的匹配结果数
    pub max_results: usize,
    /// 结果末尾的兜底搜索引擎（见 web.rs 中的前缀）
    pub default_engines: Vec<String>,
    /// 自定义中文字体路径（.ttf / .ttc / .otf），留空自动查找系统字体
    pub font_path: Option<String>,

    /// 显示应用图标
    pub show_icons: bool,
    /// 显示菜单栏图标
    pub tray_icon: bool,
    /// 记录剪贴板历史
    pub clipboard_history: bool,
    /// 剪贴板历史最多保存条数
    pub clipboard_max: usize,
    /// 在剪贴板历史中按回车时，自动粘贴到前一个应用（否则只复制）
    pub clipboard_paste: bool,
    /// 剪贴板历史记录图片（截图、复制的图片，保存为 PNG）
    pub clipboard_images: bool,
    /// 剪贴板历史记录文件（在访达中复制的文件，只记录路径）
    pub clipboard_files: bool,
    /// 换算汇率时的默认货币
    pub currency_default: String,
    /// 启用窗口管理全局快捷键 Ctrl+Option+方向键 等
    pub window_hotkeys: bool,

    /// 文件搜索默认排序："modified"（修改时间，新的在前）或 "relevance"（名称相关度）
    pub file_sort: String,
    /// 文件搜索最多显示的结果数
    pub file_max_results: usize,
    /// 除了 Spotlight，再直接扫描磁盘，补充没有被索引的文件
    pub file_fallback_scan: bool,
    /// 索引 / 扫描的目录（支持 ~/），留空 = 个人文件夹
    pub file_roots: Vec<String>,
    /// 自建文件索引（不依赖 Spotlight，支持拼音，实时跟随文件变化）
    pub file_index: bool,
    /// 不索引的目录：目录名（如 "dist"）或路径（如 "~/Movies"）
    pub file_exclude: Vec<String>,
    /// 主搜索（不输入 f）里也显示匹配的文件
    pub file_in_main_search: bool,
    /// 主搜索里最多显示几个文件
    pub file_main_max: usize,
    /// 显示文件缩略图
    pub file_thumbnails: bool,
    /// 索引目录里挂载的其他磁盘（例如挂在个人文件夹里的网络盘 ~/Kiri）也进去索引
    pub file_cross_mounts: bool,
    /// /Volumes 下的网络盘（SMB / NFS / AFP / WebDAV）挂上后自动加入索引，断开后隐藏结果
    pub file_auto_network: bool,
    /// 网络盘每隔多少分钟重新扫描一次（补上别人改的文件），0 = 只在挂上时扫描
    pub file_network_rescan_mins: u64,

    /// 输入框为空时，在使用方法下面显示多少个常用项，0 = 只显示使用方法
    pub home_recent: usize,
    /// 输入框为空时显示使用方法（关掉后首页直接显示置顶和常用）
    pub home_show_tips: bool,
    /// 快捷链接：网址、搜索模板（{query}）、文件夹、深度链接
    pub quicklinks: Vec<Quicklink>,
    /// 给结果设置的别名、置顶、全局快捷键
    pub item_custom: Vec<ItemCustom>,
    /// 脚本命令目录（兼容 Raycast Script Commands），留空 = ~/Library/Application Support/raycast-cn/scripts
    pub script_dirs: Vec<String>,

    /// 文本片段：在任意应用里输入关键词自动展开（需要「输入监控」+「辅助功能」权限）
    pub snippet_auto_expand: bool,
    /// 文本片段：插入后恢复原来的剪贴板文本
    pub snippet_restore_clipboard: bool,

    /// 大模型配置（兼容 OpenAI 接口）。api_key 可以写 "sk-…"、"env:变量名" 或 "keychain:账户名"
    pub ai_providers: Vec<AiProvider>,
    /// 默认使用的模型（ai_providers 里的 name），在 RayCN 里按 Tab 临时切换
    pub ai_default: String,
    pub ai_system_prompt: String,
    /// 连续对话时最多带上前几轮
    pub ai_history_turns: usize,
    /// 网络代理（AI、翻译、汇率都用），例如 "http://127.0.0.1:7890"；留空 = 自动使用系统代理；"direct" = 直连
    pub ai_proxy: String,
    pub ai_timeout_secs: u64,
    /// AI 命令：处理剪贴板文本的预设提示词，支持 {clipboard} {date} 等占位符
    pub ai_commands: Vec<AiCommand>,
    /// 本地知识库目录（Markdown 文件夹 / Obsidian 库 / LLM Wiki），支持 ~/
    pub kb_paths: Vec<String>,
    /// 知识库里不检索的目录：目录名（如 "10-个人生活"）或路径
    pub kb_exclude: Vec<String>,
    /// 每次最多引用几段资料
    pub kb_top_k: usize,
    /// 引用的资料最多多少字（太多会变慢、费 token）
    pub kb_max_chars: usize,
    /// 「ai 问题」默认也引用知识库；关掉后用「kb 问题」引用
    pub kb_in_ai: bool,
    /// 翻译使用的模型（name），留空 = 当前选中的模型
    pub translate_provider: String,
    /// 外文译成什么语言
    pub translate_to_native: String,
    /// 中文译成什么语言
    pub translate_to_foreign: String,
    /// 停止输入后自动翻译
    pub translate_live: bool,
    /// 截图识别文字的语言（Vision 语言代码，按顺序优先），例如 ["zh-Hans", "zh-Hant", "en-US"]
    pub ocr_languages: Vec<String>,
    /// 识别完成后自动复制
    pub ocr_copy: bool,
    /// 全局快捷键：截图识别文字 / 截图翻译，留空 = 不注册
    pub ocr_hotkey: String,
    pub ocr_translate_hotkey: String,
    /// 听写语言，例如 "zh-CN"、"en-US"、"zh-HK"
    pub dictation_locale: String,
    /// 只用本地（离线）识别，不把语音发到网络
    pub dictation_on_device_only: bool,
    /// 说完停顿几秒自动结束，0 = 只能手动结束
    pub dictation_silence_secs: f32,
    /// 单次听写最长秒数
    pub dictation_max_secs: u32,
    /// 全局快捷键：AI 对话 / 翻译选中文本 / 听写，留空 = 不注册
    pub ai_hotkey: String,
    pub translate_hotkey: String,
    pub dictation_hotkey: String,

    /// 运行命令用的 shell，留空 = $SHELL（默认 /bin/zsh）
    pub shell: String,
    /// shell 参数，命令放在最后；默认 ["-l", "-c"]（登录 shell，会读取 ~/.zprofile）
    pub shell_args: Vec<String>,
    /// 命令超时秒数，0 = 不限制
    pub shell_timeout_secs: u64,
    /// Cmd+回车 使用的终端："Terminal" 或 "iTerm"
    pub terminal: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "alt+space".into(),
            theme: "system".into(),
            theme_light: "light".into(),
            theme_dark: "dark".into(),
            accent_color: String::new(),
            font_scale: 1.0,
            window_opacity: 0.98,
            hide_on_blur: true,
            keep_search_secs: 300,
            width: 760.0,
            height: 480.0,
            max_results: 40,
            default_engines: crate::web::DEFAULT_ENGINES.iter().map(|s| s.to_string()).collect(),
            font_path: None,
            show_icons: true,
            tray_icon: true,
            clipboard_history: true,
            clipboard_max: 200,
            clipboard_paste: true,
            clipboard_images: true,
            clipboard_files: true,
            currency_default: "CNY".into(),
            window_hotkeys: true,
            file_sort: "modified".into(),
            file_max_results: 200,
            file_fallback_scan: true,
            file_roots: Vec::new(),
            file_index: true,
            file_exclude: Vec::new(),
            file_in_main_search: true,
            file_main_max: 5,
            file_thumbnails: true,
            file_cross_mounts: false,
            file_auto_network: true,
            file_network_rescan_mins: 30,
            home_recent: 5,
            home_show_tips: true,
            quicklinks: custom::defaults(),
            item_custom: Vec::new(),
            script_dirs: Vec::new(),
            snippet_auto_expand: true,
            snippet_restore_clipboard: true,
            ai_providers: ai::default_providers(),
            ai_default: "DeepSeek".into(),
            ai_system_prompt: "你是一个简洁、可靠的中文助手。回答要准确、直接，先给结论；涉及代码时给出可以直接运行的示例。".into(),
            ai_history_turns: 6,
            ai_proxy: String::new(),
            ai_timeout_secs: 120,
            ai_commands: ai::default_commands(),
            kb_paths: Vec::new(),
            kb_exclude: Vec::new(),
            kb_top_k: 6,
            kb_max_chars: 8000,
            kb_in_ai: false,
            translate_provider: String::new(),
            translate_to_native: "简体中文".into(),
            translate_to_foreign: "英语".into(),
            translate_live: true,
            ocr_languages: crate::ocr::default_languages(),
            ocr_copy: true,
            ocr_hotkey: "ctrl+alt+o".into(),
            ocr_translate_hotkey: "ctrl+alt+s".into(),
            dictation_locale: "zh-CN".into(),
            dictation_on_device_only: true,
            dictation_silence_secs: 2.5,
            dictation_max_secs: 60,
            ai_hotkey: "ctrl+alt+a".into(),
            translate_hotkey: "ctrl+alt+y".into(),
            dictation_hotkey: "ctrl+alt+v".into(),
            shell: String::new(),
            shell_args: vec!["-l".into(), "-c".into()],
            shell_timeout_secs: 60,
            terminal: "Terminal".into(),
        }
    }
}

/// keep_search_secs 取这个值表示一直保留
pub const KEEP_FOREVER: u64 = u64::MAX;

pub fn data_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("raycast-cn")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

impl Config {
    pub fn save(&self) -> Result<(), String> {
        fs::create_dir_all(data_dir()).map_err(|e| format!("无法创建配置目录：{e}"))?;
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(config_path(), text).map_err(|e| format!("保存配置失败：{e}"))
    }

    pub fn load() -> Self {
        let path = config_path();
        match fs::read_to_string(&path) {
            Ok(text) => {
                let mut cfg: Self = serde_json::from_str(&text).unwrap_or_else(|e| {
                    eprintln!("配置文件解析失败（{}）：{e}，使用默认配置", path.display());
                    Self::default()
                });
                // 旧版本的默认值 ["bd", "gg"] 升级为新的默认搜索引擎（用户自己改过的不动）
                if cfg.default_engines == ["bd", "gg"] {
                    cfg.default_engines = Self::default().default_engines;
                }
                // 把新增的字段补写进配置文件，方便用户修改
                if let Ok(new_text) = serde_json::to_string_pretty(&cfg) {
                    if new_text != text && serde_json::from_str::<Self>(&text).is_ok() {
                        let _ = fs::write(&path, new_text);
                    }
                }
                cfg
            }
            Err(_) => {
                let cfg = Self::default();
                let _ = fs::create_dir_all(data_dir());
                if let Ok(text) = serde_json::to_string_pretty(&cfg) {
                    let _ = fs::write(&path, text);
                }
                cfg
            }
        }
    }
}
