//! 内置系统命令、剪贴板、窗口管理命令

use crate::config::config_path;
use crate::matcher::build_keys;
use crate::model::{Action, Candidate, Item, Kind};
use crate::settings::Tab;
use crate::{snippets, window};

fn osa(script: &str) -> Action {
    Action::Osascript(script.to_string())
}

fn exec(program: &str, args: &[&str]) -> Action {
    Action::Exec(program.to_string(), args.iter().map(|s| s.to_string()).collect())
}

fn cmd(id: &str, title: &str, subtitle: &str, keywords: &[&str], action: Action, dangerous: bool) -> Candidate {
    let mut names: Vec<&str> = vec![title];
    names.extend_from_slice(keywords);
    let mut item = Item::new(format!("cmd:{id}"), title, subtitle, Kind::Command, action);
    if dangerous {
        item = item.dangerous();
    }
    Candidate {
        keys: build_keys(&names),
        item,
    }
}

pub fn all() -> Vec<Candidate> {
    let cfg_path = config_path().to_string_lossy().to_string();
    let mut v = vec![
        cmd("lock", "锁定屏幕", "立即关闭显示器（需开启“立即要求密码”）", &["lock", "锁屏", "suoping"], exec("pmset", &["displaysleepnow"]), false),
        cmd("sleep", "睡眠", "让 Mac 进入睡眠", &["sleep", "休眠"], exec("pmset", &["sleepnow"]), false),
        cmd("restart", "重新启动", "重启电脑", &["restart", "reboot", "重启"], osa(r#"tell application "System Events" to restart"#), true),
        cmd("shutdown", "关机", "关闭电脑", &["shutdown", "power off", "关闭电脑"], osa(r#"tell application "System Events" to shut down"#), true),
        cmd("logout", "退出登录", "注销当前用户", &["logout", "log out", "注销"], osa(r#"tell application "System Events" to log out"#), true),
        cmd("trash", "清空废纸篓", "永久删除废纸篓中的文件", &["empty trash", "垃圾桶", "回收站"], osa(r#"tell application "Finder" to empty trash"#), true),
        cmd("dark", "切换深色模式", "在深色 / 浅色外观之间切换", &["dark mode", "theme", "深色", "浅色", "暗黑"], osa(r#"tell application "System Events" to tell appearance preferences to set dark mode to not dark mode"#), false),
        cmd("mute", "切换静音", "静音 / 取消静音", &["mute", "静音", "声音"], osa("set volume output muted not (output muted of (get volume settings))"), false),
        cmd("eject", "推出所有磁盘", "推出所有可推出的外接磁盘", &["eject", "弹出", "u盘", "移动硬盘"], osa(r#"tell application "Finder" to eject (every disk whose ejectable is true)"#), false),
        cmd("screenshot", "截图", "打开系统截图工具（⇧⌘5）", &["screenshot", "截屏", "录屏"], exec("open", &["-b", "com.apple.screenshot.launcher"]), false),
        cmd(
            "ocr",
            "截图识别文字（OCR）",
            "框选屏幕区域，在本机识别文字并复制 · 空格切换成选窗口 · Esc 取消",
            &["ocr", "截图识别", "识别文字", "文字识别", "截图文字", "提取文字", "图片转文字"],
            Action::Screenshot(false),
            false,
        ),
        cmd(
            "ocr-translate",
            "截图翻译",
            "框选屏幕区域，识别文字后用大模型翻译",
            &["screenshot translate", "截图翻译", "图片翻译", "翻译截图"],
            Action::Screenshot(true),
            false,
        ),
        cmd(
            "ocr-clipboard",
            "识别剪贴板里的图片文字",
            "复制的图片、⌃⇧⌘4 截到剪贴板的图片",
            &["ocr clipboard", "剪贴板图片识别", "识别图片", "图片识别文字"],
            Action::OcrClipboard(false),
            false,
        ),
        cmd("rescan", "重新扫描应用", "安装新应用后刷新列表", &["rescan", "refresh", "刷新"], Action::Rescan, false),
        cmd("settings", "设置", "快捷键、大模型、文本片段、文件搜索等（Cmd+逗号）", &["settings", "preferences", "config", "设置", "偏好设置", "配置"], Action::OpenSettings(Tab::General), false),
        cmd("config", "打开配置文件（JSON）", "直接编辑 config.json，改完需要重启", &["config json", "配置文件"], exec("open", &["-t", cfg_path.as_str()]), false),
        cmd("quit", "退出 RayCN", "关闭启动器", &["quit", "exit", "关闭"], Action::Quit, false),
    ];

    // 更多系统命令
    let sh = |script: &str| exec("/bin/sh", &["-c", script]);
    let more: Vec<Candidate> = vec![
        cmd("vol-up", "增大音量", "音量 +10%（也可以输入 音量 50 直接设置）", &["volume up", "音量", "声音大"], osa("set volume output volume ((output volume of (get volume settings)) + 10)"), false),
        cmd("vol-down", "减小音量", "音量 -10%", &["volume down", "音量", "声音小"], osa("set volume output volume ((output volume of (get volume settings)) - 10)"), false),
        cmd("caffeinate-on", "保持唤醒", "阻止 Mac 和显示器睡眠，直到手动停止或退出 RayCN", &["caffeinate", "keep awake", "防止休眠", "不休眠", "咖啡"], Action::Caffeinate(true), false),
        cmd("caffeinate-off", "停止保持唤醒", "恢复正常的睡眠设置", &["caffeinate off", "decaffeinate", "允许休眠"], Action::Caffeinate(false), false),
        cmd("quit-app", "退出应用…", "列出正在运行的应用，回车退出，Cmd+回车 强制退出（也可以输入 quit 空格）", &["quit app", "kill", "关闭应用", "结束进程"], Action::SetQuery("quit ".into()), false),
        cmd("force-quit", "打开「强制退出应用」窗口", "相当于 Cmd+Option+Esc", &["force quit", "强制退出"], osa(r#"delay 0.3
tell application "System Events" to key code 53 using {command down, option down}"#), false),
        cmd("hide-others", "隐藏其他应用", "只保留当前应用的窗口", &["hide others", "隐藏其他"], osa(r#"delay 0.3
tell application "System Events" to set visible of (every process whose visible is true and frontmost is false) to false"#), false),
        cmd("quit-all", "退出所有应用", "保留访达和 RayCN，未保存的文档应用会提示", &["quit all", "关闭所有应用"], osa(r#"delay 0.3
tell application "System Events" to set names to name of every process whose background only is false
repeat with n in names
    set n to n as text
    if n is not in {"Finder", "访达", "RayCN", "raycast-cn"} then
        try
            tell application n to quit
        end try
    end if
end repeat"#), true),
        cmd("wifi-on", "打开 Wi-Fi", "", &["wifi on", "无线网", "无线网络"], sh(r#"dev=$(networksetup -listallhardwareports | awk '/Wi-Fi|AirPort/{getline; print $2; exit}'); [ -n "$dev" ] && networksetup -setairportpower "$dev" on"#), false),
        cmd("wifi-off", "关闭 Wi-Fi", "", &["wifi off", "无线网", "断网"], sh(r#"dev=$(networksetup -listallhardwareports | awk '/Wi-Fi|AirPort/{getline; print $2; exit}'); [ -n "$dev" ] && networksetup -setairportpower "$dev" off"#), false),
        cmd("copy-ip", "复制局域网 IP 地址", "", &["ip", "local ip", "内网 ip", "本机 ip"], sh(r#"ip=$(ipconfig getifaddr en0 || ipconfig getifaddr en1); printf %s "$ip" | pbcopy; osascript -e "display notification \"$ip\" with title \"已复制局域网 IP\"""#), false),
        cmd("copy-public-ip", "复制公网 IP 地址", "通过 api.ipify.org 查询", &["public ip", "外网 ip", "公网 ip"], sh(r#"ip=$(curl -s --max-time 8 https://api.ipify.org); printf %s "$ip" | pbcopy; osascript -e "display notification \"$ip\" with title \"已复制公网 IP\"""#), false),
        cmd("flush-dns", "清除 DNS 缓存", "需要管理员密码，在终端中执行", &["flush dns", "dns"], Action::RunInTerminal("sudo dscacheutil -flushcache; sudo killall -HUP mDNSResponder; echo 已清除 DNS 缓存".into()), false),
        cmd("toggle-hidden", "显示 / 隐藏隐藏文件", "切换访达里是否显示 . 开头的文件（会重启访达）", &["hidden files", "隐藏文件", "显示隐藏"], sh(r#"v=$(defaults read com.apple.finder AppleShowAllFiles 2>/dev/null); if [ "$v" = "1" ] || [ "$v" = "TRUE" ] || [ "$v" = "YES" ]; then defaults write com.apple.finder AppleShowAllFiles -bool false; else defaults write com.apple.finder AppleShowAllFiles -bool true; fi; killall Finder"#), false),
        cmd("toggle-desktop", "显示 / 隐藏桌面图标", "录屏、演示时隐藏桌面上的文件（会重启访达）", &["desktop icons", "桌面图标", "隐藏桌面"], sh(r#"v=$(defaults read com.apple.finder CreateDesktop 2>/dev/null); if [ "$v" = "0" ] || [ "$v" = "false" ] || [ "$v" = "NO" ]; then defaults write com.apple.finder CreateDesktop -bool true; else defaults write com.apple.finder CreateDesktop -bool false; fi; killall Finder"#), false),
        cmd("toggle-dock", "切换程序坞自动隐藏", "", &["dock autohide", "程序坞", "dock"], osa("tell application \"System Events\" to tell dock preferences to set autohide to not autohide"), false),
        cmd("toggle-menubar", "切换菜单栏自动隐藏", "", &["menu bar autohide", "菜单栏"], osa("tell application \"System Events\" to tell dock preferences to set autohide menu bar to not autohide menu bar"), false),
        cmd("restart-finder", "重启访达", "", &["restart finder", "relaunch finder"], exec("killall", &["Finder"]), false),
        cmd("restart-dock", "重启程序坞", "", &["restart dock"], exec("killall", &["Dock"]), false),
        cmd("screenshot-clip", "截图到剪贴板（选区）", "拖动选择区域，截图直接放进剪贴板", &["screenshot clipboard", "截图", "截屏"], exec("screencapture", &["-ic"]), false),
        cmd("screensaver", "启动屏幕保护程序", "", &["screensaver", "屏保"], exec("open", &["-a", "ScreenSaverEngine"]), false),
        cmd("open-trash", "打开废纸篓", "", &["trash", "垃圾桶", "回收站"], sh("open ~/.Trash"), false),
        cmd("system-info", "系统信息", "查看硬件、电池、存储等详细信息", &["system information", "about this mac", "关于本机"], exec("open", &["-a", "System Information"]), false),
        cmd("battery", "电池状态", "在通知里显示电量和是否在充电", &["battery", "电量"], sh(r#"b=$(pmset -g batt | grep -Eo '[0-9]+%;[^;]*' | head -1); osascript -e "display notification \"$b\" with title \"电池\"""#), false),
        cmd("emoji", "Emoji 表情", "搜索并插入 Emoji（也可以输入 em 空格）", &["emoji", "表情", "颜文字"], Action::SetQuery("em ".into()), false),
        cmd("world-clock", "世界时间", "主要城市的当前时间", &["world clock", "时区", "时差"], Action::SetQuery("世界时间".into()), false),
        cmd("currency", "汇率换算", "例如 100 美元、100 usd to cny、1000 日元是多少人民币", &["currency", "exchange rate", "汇率", "外汇"], Action::SetQuery("100 美元".into()), false),
    ];
    v.extend(more);

    // 系统设置面板
    let panes: [(&str, &str, &str, &[&str]); 16] = [
        ("wifi", "Wi-Fi 设置", "com.apple.wifi-settings-extension", &["wifi", "无线"]),
        ("bluetooth", "蓝牙设置", "com.apple.BluetoothSettings", &["bluetooth", "蓝牙"]),
        ("network", "网络设置", "com.apple.Network-Settings.extension", &["network", "网络"]),
        ("displays", "显示器设置", "com.apple.Displays-Settings.extension", &["display", "显示器", "分辨率", "屏幕"]),
        ("sound", "声音设置", "com.apple.Sound-Settings.extension", &["sound", "声音", "音频"]),
        ("battery", "电池设置", "com.apple.Battery-Settings.extension", &["battery", "电池", "节能"]),
        ("keyboard", "键盘设置", "com.apple.Keyboard-Settings.extension", &["keyboard", "键盘", "输入法"]),
        ("trackpad", "触控板设置", "com.apple.Trackpad-Settings.extension", &["trackpad", "触控板"]),
        ("general", "通用设置", "com.apple.systempreferences.GeneralSettings", &["general", "通用"]),
        ("storage", "存储空间", "com.apple.settings.Storage", &["storage", "存储", "磁盘空间"]),
        ("privacy", "隐私与安全性", "com.apple.settings.PrivacySecurity.extension", &["privacy", "security", "隐私", "安全", "权限"]),
        ("update", "软件更新", "com.apple.Software-Update-Settings.extension", &["software update", "更新", "升级系统"]),
        ("desktop-dock", "桌面与程序坞设置", "com.apple.Desktop-Settings.extension", &["desktop dock", "桌面", "程序坞", "台前调度"]),
        ("notifications", "通知设置", "com.apple.Notifications-Settings.extension", &["notifications", "通知"]),
        ("focus", "专注模式设置", "com.apple.Focus-Settings.extension", &["focus", "勿扰", "专注"]),
        ("wallpaper", "墙纸设置", "com.apple.Wallpaper-Settings.extension", &["wallpaper", "墙纸", "壁纸", "桌面背景"]),
    ];
    for (id, title, pane, kws) in panes {
        let mut names: Vec<&str> = kws.to_vec();
        names.push("系统设置");
        names.push("settings");
        let mut c = cmd(&format!("pane-{id}"), title, "打开系统设置中的对应页面", &names, Action::OpenUrl(format!("x-apple.systempreferences:{pane}")), false);
        c.item.badge = "设".into();
        v.push(c);
    }

    // 文本片段
    let mut sn = cmd("snippets", "文本片段", "搜索并插入常用文本（也可以输入 sn 空格）", &["snippets", "snippet", "片段", "模板", "常用语"], Action::SetQuery("sn ".into()), false);
    sn.item.kind = Kind::Snippet;
    sn.item.badge = "片".into();
    v.push(sn);
    let _ = snippets::path();
    let mut sn_edit = cmd("snippets-edit", "管理文本片段", "在设置里新建、修改、删除片段", &["edit snippets", "片段", "管理片段", "编辑片段"], Action::OpenSettings(Tab::Snippets), false);
    sn_edit.item.kind = Kind::Snippet;
    sn_edit.item.badge = "编".into();
    v.push(sn_edit);

    // AI / 翻译 / 听写
    let mut ai_chat = cmd("ai-chat", "AI 对话", "向大模型提问（也可以输入 ai 空格 或 ? 开头），Tab 切换模型", &["ai", "chat", "gpt", "deepseek", "人工智能", "问答", "大模型"], Action::SetQuery("ai ".into()), false);
    ai_chat.item.kind = Kind::Ai;
    ai_chat.item.badge = "AI".into();
    v.push(ai_chat);
    let mut tr = cmd("translate", "翻译", "用大模型翻译（也可以输入 fy 空格），中文译英文、外文译中文", &["translate", "fanyi", "tr", "翻译"], Action::SetQuery("fy ".into()), false);
    tr.item.kind = Kind::Translate;
    tr.item.badge = "译".into();
    v.push(tr);
    let mut dt = cmd("dictation", "听写", "macOS 本地语音识别，说完自动结束，回车粘贴", &["dictation", "dictate", "voice", "语音输入", "语音转文字", "dt"], Action::StartDictation, false);
    dt.item.kind = Kind::Dictation;
    dt.item.badge = "听".into();
    v.push(dt);
    let mut sys_dt = cmd("system-dictation", "系统听写（在当前应用中）", "在前一个应用里直接启动 macOS 自带的听写", &["system dictation", "系统听写"], Action::SystemDictation, false);
    sys_dt.item.kind = Kind::Dictation;
    sys_dt.item.badge = "系".into();
    v.push(sys_dt);
    let mut ai_cfg = cmd("ai-config", "配置大模型（API Key、模型）", "在设置里添加模型、填写 API Key、测试连接", &["ai config", "api key", "模型配置", "大模型设置"], Action::OpenSettings(Tab::Ai), false);
    ai_cfg.item.kind = Kind::Ai;
    ai_cfg.item.badge = "设".into();
    v.push(ai_cfg);

    // 剪贴板历史
    let mut clip = cmd("clipboard", "剪贴板历史", "查看、搜索并粘贴最近复制过的内容（也可以输入 cb 空格）", &["clipboard", "history", "粘贴板", "复制记录"], Action::SetQuery("cb ".into()), false);
    clip.item.kind = Kind::Clip;
    clip.item.badge = "贴".into();
    v.push(clip);

    // 窗口管理
    for info in window::LAYOUTS {
        let sub = match info.key {
            Some((_, label)) => format!("调整前一个应用的窗口 · 快捷键 Ctrl+Option+{label}"),
            None => "调整前一个应用的窗口".to_string(),
        };
        let mut kws: Vec<&str> = info.keywords.to_vec();
        kws.extend_from_slice(&["window", "窗口"]);
        let mut c = cmd(&format!("win-{}", info.id), info.title, &sub, &kws, Action::Window(info.layout), false);
        c.item.kind = Kind::Window;
        v.push(c);
    }

    // 常用文件夹
    let folders = [
        ("downloads", "下载", dirs::download_dir()),
        ("desktop", "桌面", dirs::desktop_dir()),
        ("documents", "文稿", dirs::document_dir()),
        ("home", "个人文件夹", dirs::home_dir()),
    ];
    for (id, name, dir) in folders {
        if let Some(dir) = dir {
            let sub = dir.display().to_string();
            let mut c = cmd(&format!("folder-{id}"), &format!("打开{name}文件夹"), &sub, &[id, name], Action::Open(dir), false);
            c.item.kind = Kind::File;
            c.item.badge = "夹".into();
            v.push(c);
        }
    }
    v
}
