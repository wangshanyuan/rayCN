//! RayCN —— 中文 macOS 启动器
//!
//! 功能：应用搜索（中文名 / 全拼 / 首字母 / 英文名，带应用图标）、计算与换算（单位 / 汇率 / 时区 / 日期）、Emoji、网页搜索、
//! 文件搜索（Spotlight 索引）、文本片段、AI 对话 / 翻译 / 听写、运行命令、剪贴板历史、窗口管理、系统命令、菜单栏图标，
//! 全局快捷键唤起（默认 Option+Space）。

mod ai;
mod app;
mod apps;
mod calc;
mod clipboard;
mod cloud;
mod commands;
mod config;
mod convert;
mod custom;
mod dictation;
mod emoji;
mod file_index;
mod files;
mod fonts;
mod icons;
mod kb;
mod keytap;
mod matcher;
mod model;
mod mounts;
mod net;
mod ocr;
mod panel;
mod platform;
mod scripts;
mod settings;
mod shell;
mod snippets;
mod theme;
mod thumbs;
mod tray;
mod usage;
mod web;
mod window;

use eframe::egui;

fn main() {
    let cfg = config::Config::load();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RayCN")
            .with_inner_size([cfg.width, cfg.height])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop),
        centered: true,
        ..Default::default()
    };

    let result = eframe::run_native(
        "raycast-cn",
        options,
        Box::new(move |cc| Ok(Box::new(app::LauncherApp::new(cc, cfg)))),
    );

    if let Err(e) = result {
        eprintln!("RayCN 启动失败：{e}");
    }
}
