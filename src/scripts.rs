//! 脚本命令：兼容 Raycast Script Commands（https://github.com/raycast/script-commands）
//!
//! 把脚本放进脚本文件夹（默认 ~/Library/Application Support/raycast-cn/scripts，可以在设置里加别的目录），
//! 脚本开头用注释写元数据，就会变成一个可以搜索的命令：
//!
//! ```bash
//! #!/bin/bash
//! # @raycast.schemaVersion 1
//! # @raycast.title 搜索 GitHub
//! # @raycast.mode silent
//! # @raycast.icon 🐙
//! # @raycast.argument1 { "type": "text", "placeholder": "关键词", "percentEncoded": true }
//! open "https://github.com/search?q=$1"
//! ```
//!
//! 支持的元数据：title、mode（fullOutput / compact / silent / inline）、packageName、icon（Emoji 或图片路径）、
//! description、currentDirectoryPath、needsConfirmation、refreshTime（inline）、argument1~3（text / password / dropdown，
//! placeholder、optional、percentEncoded、data）。任何语言都可以：bash、zsh、Python、Node、Ruby、Swift、AppleScript……

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::Value;

use crate::config::data_dir;
use crate::{platform, shell};

/// 只读取脚本开头这么多字节来找元数据
const HEAD_BYTES: u64 = 16 * 1024;
const MAX_DEPTH: usize = 3;
const MAX_SCRIPTS: usize = 2000;
const INLINE_DEFAULT: Duration = Duration::from_secs(60);
const INLINE_MIN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 显示全部输出
    FullOutput,
    /// 显示最后一行
    Compact,
    /// 关闭窗口，用通知显示最后一行
    Silent,
    /// 第一行输出直接显示在列表里，定时刷新
    Inline,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "fulloutput" => Mode::FullOutput,
            "compact" => Mode::Compact,
            "silent" => Mode::Silent,
            "inline" => Mode::Inline,
            _ => return None,
        })
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::FullOutput => "fullOutput",
            Mode::Compact => "compact",
            Mode::Silent => "silent",
            Mode::Inline => "inline",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::FullOutput => "显示输出",
            Mode::Compact => "显示最后一行",
            Mode::Silent => "静默",
            Mode::Inline => "内联",
        }
    }

    pub const ALL: [Mode; 4] = [Mode::FullOutput, Mode::Compact, Mode::Silent, Mode::Inline];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgKind {
    Text,
    Password,
    Dropdown,
}

#[derive(Clone, Debug)]
pub struct ScriptArg {
    pub kind: ArgKind,
    pub placeholder: String,
    pub optional: bool,
    pub percent_encoded: bool,
    /// 下拉选项：(显示名, 值)
    pub options: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Script {
    pub path: PathBuf,
    pub title: String,
    pub mode: Mode,
    pub package: String,
    /// Emoji 图标
    pub icon_text: Option<String>,
    /// 图片图标（PNG / JPEG）
    pub icon_path: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub needs_confirmation: bool,
    pub args: Vec<ScriptArg>,
    pub description: String,
    pub refresh: Option<Duration>,
    /// 解释器（来自第一行的 #!，或按扩展名推断）；空 = 直接运行
    interpreter: Vec<String>,
}

impl Script {
    pub fn id(&self) -> String {
        format!("script:{}", self.path.display())
    }

    pub fn has_required_args(&self) -> bool {
        self.args.iter().any(|a| !a.optional)
    }

    /// 在 shell 里运行的命令行（cd 到工作目录，再用解释器运行脚本）
    pub fn command_line(&self, args: &[String]) -> String {
        let dir = self.cwd.clone().or_else(|| self.path.parent().map(Path::to_path_buf));
        let mut parts: Vec<String> = self.interpreter.iter().map(|s| shell::quote(s)).collect();
        parts.push(shell::quote(&self.path.to_string_lossy()));
        for a in args {
            parts.push(shell::quote(a));
        }
        let cmd = parts.join(" ");
        match dir {
            Some(d) => format!("cd {} && {cmd}", shell::quote(&d.to_string_lossy())),
            None => cmd,
        }
    }

    /// 参数值处理（percentEncoded 的参数做 URL 编码）
    pub fn prepare_args(&self, values: &[String]) -> Vec<String> {
        self.args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let v = values.get(i).cloned().unwrap_or_default();
                if a.percent_encoded {
                    crate::web::encode(&v)
                } else {
                    v
                }
            })
            .collect()
    }

    /// 列表里的副标题
    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.package.is_empty() {
            parts.push(self.package.clone());
        }
        if !self.description.is_empty() {
            parts.push(self.description.clone());
        } else {
            parts.push(format!("脚本 · {}", self.mode.label()));
        }
        if !self.args.is_empty() {
            let names: Vec<&str> = self.args.iter().map(|a| a.placeholder.as_str()).collect();
            parts.push(format!("参数：{}", names.join("、")));
        }
        parts.join(" · ")
    }
}

fn expand_home(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    if s == "~" {
        if let Some(h) = dirs::home_dir() {
            return h;
        }
    }
    PathBuf::from(s)
}

fn parse_refresh(s: &str) -> Option<Duration> {
    let s = s.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: u64 = num.parse().ok()?;
    let secs = match unit.trim() {
        "" | "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86400,
        _ => return None,
    };
    Some(Duration::from_secs(secs).max(INLINE_MIN))
}

fn parse_arg(json: &str) -> Result<ScriptArg, String> {
    let v: Value = serde_json::from_str(json.trim()).map_err(|e| format!("参数不是有效的 JSON：{e}"))?;
    let kind = match v["type"].as_str().unwrap_or("text") {
        "password" => ArgKind::Password,
        "dropdown" => ArgKind::Dropdown,
        _ if v["secure"].as_bool() == Some(true) => ArgKind::Password,
        _ => ArgKind::Text,
    };
    let options: Vec<(String, String)> = v["data"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let title = o["title"].as_str()?.to_string();
                    let value = o["value"].as_str().map(String::from).unwrap_or_else(|| title.clone());
                    Some((title, value))
                })
                .collect()
        })
        .unwrap_or_default();
    if kind == ArgKind::Dropdown && options.is_empty() {
        return Err("下拉参数（dropdown）没有 data 选项".into());
    }
    Ok(ScriptArg {
        kind,
        placeholder: v["placeholder"].as_str().unwrap_or("").to_string(),
        optional: v["optional"].as_bool().unwrap_or(false),
        percent_encoded: v["percentEncoded"].as_bool().unwrap_or(false),
        options,
    })
}

fn interpreter_for(path: &Path, text: &str) -> Vec<String> {
    if let Some(first) = text.lines().next() {
        if let Some(sb) = first.strip_prefix("#!") {
            let parts: Vec<String> = sb.split_whitespace().map(String::from).collect();
            if !parts.is_empty() {
                return parts;
            }
        }
    }
    let env = |p: &str| vec!["/usr/bin/env".to_string(), p.to_string()];
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "sh" | "bash" => vec!["/bin/bash".into()],
        "zsh" => vec!["/bin/zsh".into()],
        "py" => env("python3"),
        "js" | "mjs" => env("node"),
        "rb" => env("ruby"),
        "swift" => env("swift"),
        "applescript" | "scpt" => vec!["/usr/bin/osascript".into()],
        "php" => env("php"),
        "pl" => env("perl"),
        "lua" => env("lua"),
        _ => Vec::new(),
    }
}

/// 解析脚本元数据
pub fn parse(path: &Path, text: &str) -> Result<Script, String> {
    let mut meta: HashMap<String, String> = HashMap::new();
    for line in text.lines().take(300) {
        let Some(pos) = line.find("@raycast.") else { continue };
        let rest = &line[pos + "@raycast.".len()..];
        let (key, value) = match rest.find(char::is_whitespace) {
            Some(i) => (&rest[..i], rest[i..].trim()),
            None => (rest.trim(), ""),
        };
        meta.entry(key.to_string()).or_insert_with(|| value.to_string());
    }
    if meta.is_empty() {
        return Err("没有 @raycast. 元数据".into());
    }
    let title = meta
        .get("title")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or("缺少 @raycast.title")?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let refresh = meta.get("refreshTime").and_then(|s| parse_refresh(s));
    let mut mode = meta.get("mode").and_then(|m| Mode::parse(m)).unwrap_or(Mode::FullOutput);
    // 和 Raycast 一样：inline 没写 refreshTime 时按 compact 处理
    if mode == Mode::Inline && refresh.is_none() {
        mode = Mode::Compact;
    }

    let mut icon_text = None;
    let mut icon_path = None;
    if let Some(icon) = meta.get("icon").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let lower = icon.to_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            // 网络图片暂不支持，显示默认图标
        } else if [".png", ".jpg", ".jpeg"].iter().any(|e| lower.ends_with(e)) {
            let p = expand_home(icon);
            icon_path = Some(if p.is_absolute() { p } else { dir.join(p) });
        } else {
            icon_text = Some(icon.chars().take(4).collect());
        }
    }

    let cwd = meta.get("currentDirectoryPath").map(|s| s.trim()).filter(|s| !s.is_empty()).map(|s| {
        let p = expand_home(s);
        if p.is_absolute() {
            p
        } else {
            dir.join(p)
        }
    });

    let mut args = Vec::new();
    for n in 1..=3 {
        if let Some(json) = meta.get(&format!("argument{n}")) {
            args.push(parse_arg(json).map_err(|e| format!("argument{n}：{e}"))?);
        }
    }

    let package = meta
        .get("packageName")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());

    Ok(Script {
        path: path.to_path_buf(),
        title,
        mode,
        package,
        icon_text,
        icon_path,
        cwd,
        needs_confirmation: meta.get("needsConfirmation").map(|v| v.trim() == "true").unwrap_or(false),
        args,
        description: meta.get("description").map(|s| s.trim().to_string()).unwrap_or_default(),
        refresh,
        interpreter: interpreter_for(path, text),
    })
}

const SKIP_EXTS: &[&str] = &[
    "md", "txt", "png", "jpg", "jpeg", "gif", "svg", "json", "yml", "yaml", "lock", "plist", "icns", "pdf", "zip",
];

/// 扫描脚本目录，返回 (脚本, 警告)
pub fn scan(dirs: &[PathBuf]) -> (Vec<Script>, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    for d in dirs {
        if !d.is_dir() {
            warnings.push(format!("目录不存在：{}", d.display()));
            continue;
        }
        walk(d, 0, &mut out, &mut warnings, &mut seen);
    }
    out.sort_by(|a, b| a.package.cmp(&b.package).then(a.title.cmp(&b.title)));
    (out, warnings)
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Script>, warnings: &mut Vec<String>, seen: &mut HashSet<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= MAX_SCRIPTS {
            return;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if depth < MAX_DEPTH && !["images", "node_modules", "_enabled-commands"].contains(&name.as_str()) {
                walk(&path, depth + 1, out, warnings, seen);
            }
            continue;
        }
        // 文件名带 .template. 的需要先修改里面的配置（Raycast 社区仓库的约定）
        if name.contains(".template.") {
            continue;
        }
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
        if SKIP_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(real) {
            continue;
        }
        let Ok(f) = fs::File::open(&path) else { continue };
        let mut buf = Vec::new();
        if f.take(HEAD_BYTES).read_to_end(&mut buf).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        if !text.contains("@raycast.") {
            continue;
        }
        match parse(&path, &text) {
            Ok(s) => out.push(s),
            Err(err) => warnings.push(format!("{name}：{err}")),
        }
    }
}

pub fn default_dir() -> PathBuf {
    data_dir().join("scripts")
}

/// 配置里的脚本目录（留空 = 默认目录）
pub fn resolve_dirs(cfg_dirs: &[String]) -> Vec<PathBuf> {
    let v: Vec<PathBuf> = cfg_dirs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(expand_home)
        .collect();
    if v.is_empty() {
        vec![default_dir()]
    } else {
        v
    }
}

#[cfg(unix)]
fn make_executable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn make_executable(_p: &Path) {}

const EXAMPLES: &[(&str, &str)] = &[
    (
        "system-info.sh",
        r#"#!/bin/bash

# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title 系统概况
# @raycast.mode fullOutput

# Optional parameters:
# @raycast.icon 💻
# @raycast.packageName 示例脚本
# @raycast.description 系统版本、运行时间、磁盘空间

echo "== 系统版本 =="
sw_vers
echo
echo "== 运行时间 =="
uptime
echo
echo "== 磁盘空间 =="
df -h / | tail -1
"#,
    ),
    (
        "copy-uuid.sh",
        r#"#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title 复制随机 UUID
# @raycast.mode silent
# @raycast.icon 🔑
# @raycast.packageName 示例脚本

uuid=$(uuidgen | tr '[:upper:]' '[:lower:]')
printf '%s' "$uuid" | pbcopy
echo "已复制 $uuid"
"#,
    ),
    (
        "search-github.sh",
        r#"#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title 搜索 GitHub 仓库
# @raycast.mode silent
# @raycast.icon 🐙
# @raycast.packageName 示例脚本
# @raycast.argument1 { "type": "text", "placeholder": "关键词", "percentEncoded": true }
# @raycast.argument2 { "type": "dropdown", "placeholder": "排序", "optional": true, "data": [{"title": "最佳匹配", "value": ""}, {"title": "星标最多", "value": "stars"}, {"title": "最近更新", "value": "updated"}] }

open "https://github.com/search?q=$1&type=repositories&s=$2&o=desc"
echo "已在浏览器中搜索"
"#,
    ),
    (
        "battery.sh",
        r#"#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title 电池电量
# @raycast.mode inline
# @raycast.refreshTime 1m
# @raycast.icon 🔋
# @raycast.packageName 示例脚本

pmset -g batt | grep -Eo '[0-9]+%;[^;]*' | head -1
"#,
    ),
];

/// 第一次运行时创建默认脚本目录和示例脚本
pub fn ensure_default_dir() {
    let d = default_dir();
    if d.exists() {
        return;
    }
    if fs::create_dir_all(&d).is_err() {
        return;
    }
    for (name, body) in EXAMPLES {
        let p = d.join(name);
        if fs::write(&p, body).is_ok() {
            make_executable(&p);
        }
    }
}

/// 新建脚本（bash），返回文件路径
pub fn create_script(dir: &Path, title: &str, mode: Mode) -> Result<PathBuf, String> {
    let title = title.trim();
    let title = if title.is_empty() { "新脚本" } else { title };
    fs::create_dir_all(dir).map_err(|e| format!("无法创建目录：{e}"))?;
    let base: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let base = base.trim_matches('-').to_string();
    let base = if base.is_empty() { "script".to_string() } else { base };
    let mut p = dir.join(format!("{base}.sh"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base}-{n}.sh"));
        n += 1;
    }
    let refresh = if mode == Mode::Inline { "\n# @raycast.refreshTime 1m" } else { "" };
    let body = format!(
        r#"#!/bin/bash

# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title {title}
# @raycast.mode {mode}{refresh}

# Optional parameters:
# @raycast.icon 🤖
# @raycast.packageName 我的脚本
# @raycast.description 在这里写说明
# 需要参数时参考：https://github.com/raycast/script-commands/blob/master/documentation/ARGUMENTS.md

echo "Hello from {title}，参数：$1"
"#,
        mode = mode.key()
    );
    fs::write(&p, body).map_err(|e| format!("无法写入脚本：{e}"))?;
    make_executable(&p);
    Ok(p)
}

// ───────────────────────── 运行 ─────────────────────────

/// 用来在后台运行脚本的 shell 设置（和「运行命令」用同一个 shell，保证 PATH 一致）
#[derive(Clone, Debug)]
pub struct Runner {
    shell: String,
    shell_args: Vec<String>,
    timeout: Duration,
}

impl Runner {
    pub fn new(shell: &str, args: &[String], timeout_secs: u64) -> Self {
        let shell = if shell.trim().is_empty() {
            std::env::var("SHELL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/bin/zsh".to_string())
        } else {
            shell.trim().to_string()
        };
        let shell_args = if args.is_empty() {
            vec!["-l".to_string(), "-c".to_string()]
        } else {
            args.to_vec()
        };
        // 0 = 不限制：后台运行的脚本还是给一个很长的上限，避免卡住的进程永远留着
        let timeout = Duration::from_secs(if timeout_secs == 0 { 3600 } else { timeout_secs });
        Self {
            shell,
            shell_args,
            timeout,
        }
    }

    /// 运行并收集输出：(是否成功, 标准输出, 错误输出)
    pub fn capture(&self, script: &Script, args: &[String]) -> Result<(bool, String, String), String> {
        let cmd = script.command_line(args);
        let mut child = Command::new(&self.shell)
            .args(&self.shell_args)
            .arg(&cmd)
            .current_dir(dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("无法运行脚本：{e}"))?;
        let mut out = child.stdout.take();
        let mut err = child.stderr.take();
        let t_out = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(o) = out.as_mut() {
                let _ = o.read_to_end(&mut b);
            }
            b
        });
        let t_err = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(e) = err.as_mut() {
                let _ = e.read_to_end(&mut b);
            }
            b
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) => {}
                Err(_) => break None,
            }
            if start.elapsed() > self.timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("运行超过 {} 秒，已终止", self.timeout.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let o = t_out.join().unwrap_or_default();
        let e = t_err.join().unwrap_or_default();
        Ok((
            status.map(|s| s.success()).unwrap_or(false),
            String::from_utf8_lossy(&o).into_owned(),
            String::from_utf8_lossy(&e).into_owned(),
        ))
    }
}

fn clean_lines(s: &str) -> Vec<String> {
    s.lines()
        .map(|l| shell::clean_line(l.as_bytes()))
        .filter(|l| !l.trim().is_empty())
        .collect()
}

pub fn last_line(s: &str) -> Option<String> {
    clean_lines(s).pop()
}

pub fn first_line(s: &str) -> Option<String> {
    clean_lines(s).into_iter().next()
}

/// (是否成功, 要显示的一行)
fn summarize(mode: Mode, r: Result<(bool, String, String), String>) -> (bool, String) {
    match r {
        Err(e) => (false, e),
        Ok((ok, out, err)) => {
            let line = if mode == Mode::Inline && ok { first_line(&out) } else { last_line(&out) };
            let line = if ok { line } else { line.or_else(|| last_line(&err)) };
            let text = line.unwrap_or_else(|| if ok { "完成".to_string() } else { "运行失败（退出码不是 0）".to_string() });
            (ok, text)
        }
    }
}

/// 快捷键直接运行（不打开 RayCN），完成后用系统通知显示最后一行
pub fn run_detached(script: Script, runner: Runner) {
    std::thread::spawn(move || {
        let (ok, msg) = summarize(script.mode, runner.capture(&script, &[]));
        let title = if ok { script.title.clone() } else { format!("{}：失败", script.title) };
        platform::notify(&title, &msg);
    });
}

#[derive(Clone, Debug)]
struct InlineState {
    text: String,
    ok: bool,
    at: Instant,
    running: bool,
}

/// 后台运行完成的结果（compact 模式显示在底栏）
pub struct RunResult {
    pub title: String,
    pub ok: bool,
    pub message: String,
}

pub struct ScriptStore {
    pub list: Vec<Script>,
    pub warnings: Vec<String>,
    dirs: Vec<PathBuf>,
    last_scan: Option<Instant>,
    runner: Runner,
    inline: Arc<Mutex<HashMap<PathBuf, InlineState>>>,
    results: Arc<Mutex<Vec<RunResult>>>,
    version: Arc<AtomicU64>,
}

impl ScriptStore {
    pub fn new(dirs: Vec<PathBuf>, runner: Runner) -> Self {
        ensure_default_dir();
        let mut s = Self {
            list: Vec::new(),
            warnings: Vec::new(),
            dirs,
            last_scan: None,
            runner,
            inline: Arc::new(Mutex::new(HashMap::new())),
            results: Arc::new(Mutex::new(Vec::new())),
            version: Arc::new(AtomicU64::new(0)),
        };
        s.rescan();
        s
    }

    pub fn configure(&mut self, dirs: Vec<PathBuf>, runner: Runner) {
        self.dirs = dirs;
        self.runner = runner;
        self.rescan();
    }

    pub fn rescan(&mut self) {
        let (list, warnings) = scan(&self.dirs);
        self.list = list;
        self.warnings = warnings;
        self.last_scan = Some(Instant::now());
    }

    /// 距离上次扫描超过 `max_age` 才重新扫描，返回是否扫描了
    pub fn rescan_if_stale(&mut self, max_age: Duration) -> bool {
        if self.last_scan.map_or(true, |t| t.elapsed() >= max_age) {
            self.rescan();
            true
        } else {
            false
        }
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    pub fn runner(&self) -> Runner {
        self.runner.clone()
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn take_results(&self) -> Vec<RunResult> {
        self.results.lock().map(|mut r| std::mem::take(&mut *r)).unwrap_or_default()
    }

    fn spawn_run(&self, script: Script, args: Vec<String>, notify: bool, report: bool, ctx: &egui::Context) {
        let runner = self.runner.clone();
        let inline = self.inline.clone();
        let results = self.results.clone();
        let version = self.version.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (ok, msg) = summarize(script.mode, runner.capture(&script, &args));
            if script.mode == Mode::Inline {
                if let Ok(mut m) = inline.lock() {
                    m.insert(
                        script.path.clone(),
                        InlineState {
                            text: msg.clone(),
                            ok,
                            at: Instant::now(),
                            running: false,
                        },
                    );
                }
            }
            if notify {
                let title = if ok { script.title.clone() } else { format!("{}：失败", script.title) };
                platform::notify(&title, &msg);
            }
            if report {
                if let Ok(mut r) = results.lock() {
                    r.push(RunResult {
                        title: script.title.clone(),
                        ok,
                        message: msg,
                    });
                }
            }
            version.fetch_add(1, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    /// 在后台运行（compact / silent / inline）；`notify` = 完成后发系统通知
    pub fn run_background(&self, i: usize, args: Vec<String>, notify: bool, ctx: &egui::Context) {
        let Some(script) = self.list.get(i).cloned() else { return };
        if script.mode == Mode::Inline {
            if let Ok(mut m) = self.inline.lock() {
                if let Some(st) = m.get_mut(&script.path) {
                    st.running = true;
                }
            }
        }
        self.spawn_run(script, args, notify, true, ctx);
    }

    /// 内联脚本的当前结果；过期了就在后台刷新。返回 (文字, 是否成功)，None = 还没有结果
    pub fn inline_text(&self, i: usize, ctx: &egui::Context) -> Option<(String, bool)> {
        let script = self.list.get(i)?;
        if script.mode != Mode::Inline {
            return None;
        }
        let refresh = script.refresh.unwrap_or(INLINE_DEFAULT);
        let (cached, stale) = {
            let mut m = self.inline.lock().ok()?;
            let st = m.get(&script.path).cloned();
            let stale = st.as_ref().map_or(true, |s| !s.running && s.at.elapsed() >= refresh);
            if stale {
                let entry = m.entry(script.path.clone()).or_insert(InlineState {
                    text: String::new(),
                    ok: true,
                    at: Instant::now(),
                    running: true,
                });
                entry.running = true;
            }
            (st, stale)
        };
        if stale {
            self.spawn_run(script.clone(), Vec::new(), false, false, ctx);
        }
        cached.filter(|s| !s.text.is_empty()).map(|s| (s.text, s.ok))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"#!/usr/bin/env python3
# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title Search Flights
# @raycast.mode silent

# Optional parameters:
# @raycast.icon 🛩
# @raycast.packageName Web Searches
# @raycast.needsConfirmation true
# @raycast.argument1 { "type": "text", "placeholder": "from city", "percentEncoded": true }
# @raycast.argument2 { "type": "text", "placeholder": "to city", "optional": true }
# @raycast.argument3 { "type": "dropdown", "placeholder": "class", "data": [{"title": "Economy", "value": "e"}, {"title": "Business", "value": "b"}] }
print("hi")
"#;

    #[test]
    fn parses_metadata() {
        let s = parse(Path::new("/x/web/flights.py"), SAMPLE).unwrap();
        assert_eq!(s.title, "Search Flights");
        assert_eq!(s.mode, Mode::Silent);
        assert_eq!(s.package, "Web Searches");
        assert_eq!(s.icon_text.as_deref(), Some("🛩"));
        assert!(s.needs_confirmation);
        assert_eq!(s.args.len(), 3);
        assert!(s.args[0].percent_encoded);
        assert!(s.args[1].optional);
        assert_eq!(s.args[2].kind, ArgKind::Dropdown);
        assert_eq!(s.args[2].options[1], ("Business".to_string(), "b".to_string()));
        assert_eq!(s.interpreter, vec!["/usr/bin/env", "python3"]);
    }

    #[test]
    fn defaults_and_errors() {
        let s = parse(Path::new("/x/tools/a.sh"), "# @raycast.title A\n# @raycast.mode inline\n").unwrap();
        // inline 没有 refreshTime → compact
        assert_eq!(s.mode, Mode::Compact);
        assert_eq!(s.package, "tools");
        assert_eq!(s.interpreter, vec!["/bin/bash"]);
        assert!(parse(Path::new("/x/a.sh"), "# @raycast.mode silent\n").is_err());
        assert!(parse(Path::new("/x/a.sh"), "# @raycast.title A\n# @raycast.argument1 {bad\n").is_err());
        let js = "// @raycast.title J\n// @raycast.mode fullOutput\n// @raycast.icon ./icon.png\n";
        let s = parse(Path::new("/x/j/b.js"), js).unwrap();
        assert_eq!(s.icon_path, Some(PathBuf::from("/x/j/./icon.png")));
        assert_eq!(s.interpreter, vec!["/usr/bin/env", "node"]);
    }

    #[test]
    fn refresh_times() {
        assert_eq!(parse_refresh("1m"), Some(Duration::from_secs(60)));
        assert_eq!(parse_refresh("5s"), Some(Duration::from_secs(10)));
        assert_eq!(parse_refresh("12h"), Some(Duration::from_secs(43200)));
        assert_eq!(parse_refresh("x"), None);
    }

    #[test]
    fn command_lines() {
        let s = parse(Path::new("/x/my dir/a.sh"), "# @raycast.title A\n# @raycast.mode compact\n").unwrap();
        assert_eq!(s.command_line(&["it's".into()]), "cd '/x/my dir' && '/bin/bash' '/x/my dir/a.sh' 'it'\\''s'");
    }

    #[test]
    fn summaries() {
        let r = summarize(Mode::Compact, Ok((true, "a\nb\n\n".into(), String::new())));
        assert_eq!(r, (true, "b".to_string()));
        let r = summarize(Mode::Inline, Ok((true, "first\nsecond\n".into(), String::new())));
        assert_eq!(r.1, "first");
        let r = summarize(Mode::Compact, Ok((false, String::new(), "boom\n".into())));
        assert_eq!(r, (false, "boom".to_string()));
    }
}
