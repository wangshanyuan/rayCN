//! 在输入框中直接运行命令：`> 命令` 或 `$ 命令`（中文输入法下的 》＞ ￥ 也可以）
//!
//! - 回车：在 RayCN 里运行，输出实时显示在结果列表中（默认 60 秒超时）
//! - Cmd+回车：在终端（Terminal / iTerm）中运行，适合需要输入密码或交互的命令
//! - 命令历史保存在 ~/Library/Application Support/raycast-cn/shell_history.json

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::Chars;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::config::data_dir;
use crate::platform;

/// 最多保留的输出行数（更早的丢弃）
const MAX_LINES: usize = 5000;
const MAX_LINE_CHARS: usize = 2000;
const HISTORY_MAX: usize = 100;
/// 运行中每隔多久刷新一次界面（更新耗时）
const TICK: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Exited(i32),
    /// 被信号终止（没有退出码）
    Signaled,
    TimedOut,
    /// 用户手动停止
    Stopped,
    /// 无法启动
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct RunView {
    pub cmd: String,
    pub lines: Vec<String>,
    /// 因为超过 MAX_LINES 而丢弃的行数
    pub dropped: usize,
    pub status: Status,
    pub elapsed: Duration,
}

struct Run {
    id: u64,
    cmd: String,
    lines: VecDeque<String>,
    dropped: usize,
    status: Status,
    started: Instant,
    finished: Option<Instant>,
}

type Slot = Arc<Mutex<Option<Run>>>;

pub struct ShellRunner {
    slot: Slot,
    version: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    next_id: u64,
    shell: String,
    args: Vec<String>,
    timeout: Duration,
    history: Vec<String>,
}

fn history_path() -> PathBuf {
    data_dir().join("shell_history.json")
}

impl ShellRunner {
    /// `shell` 为空时使用 $SHELL（默认 /bin/zsh）；`args` 为空时使用 ["-l", "-c"]
    pub fn new(shell: &str, args: &[String], timeout_secs: u64) -> Self {
        let shell = if shell.trim().is_empty() {
            std::env::var("SHELL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/bin/zsh".to_string())
        } else {
            shell.trim().to_string()
        };
        let args = if args.is_empty() {
            vec!["-l".to_string(), "-c".to_string()]
        } else {
            args.to_vec()
        };
        let history = fs::read_to_string(history_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            slot: Arc::new(Mutex::new(None)),
            version: Arc::new(AtomicU64::new(0)),
            cancel: Arc::new(AtomicBool::new(false)),
            next_id: 1,
            shell,
            args,
            timeout: Duration::from_secs(timeout_secs),
            history,
        }
    }

    pub fn shell_name(&self) -> &str {
        Path::new(&self.shell)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&self.shell)
    }

    pub fn timeout_secs(&self) -> u64 {
        self.timeout.as_secs()
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    pub fn add_history(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        self.history.retain(|h| h != cmd);
        self.history.insert(0, cmd.to_string());
        self.history.truncate(HISTORY_MAX);
        let _ = fs::create_dir_all(data_dir());
        if let Ok(text) = serde_json::to_string(&self.history) {
            let _ = fs::write(history_path(), text);
        }
    }

    /// 每次有新输出或状态变化都会增加，用于判断界面是否需要刷新
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn view(&self) -> Option<RunView> {
        let s = self.slot.lock().ok()?;
        let r = s.as_ref()?;
        let end = r.finished.unwrap_or_else(Instant::now);
        Some(RunView {
            cmd: r.cmd.clone(),
            lines: r.lines.iter().cloned().collect(),
            dropped: r.dropped,
            status: r.status.clone(),
            elapsed: end.duration_since(r.started),
        })
    }

    /// 在后台运行命令（会停止上一个还在运行的命令）
    pub fn run(&mut self, cmd: &str, ctx: &egui::Context) {
        let cmd = cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        self.add_history(&cmd);
        self.run_quiet(&cmd, ctx);
    }

    /// 运行，但不记进命令历史（脚本命令用）
    pub fn run_quiet(&mut self, cmd: &str, ctx: &egui::Context) {
        let cmd = cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }

        self.cancel.store(true, Ordering::SeqCst);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();

        let id = self.next_id;
        self.next_id += 1;
        if let Ok(mut s) = self.slot.lock() {
            *s = Some(Run {
                id,
                cmd: cmd.clone(),
                lines: VecDeque::new(),
                dropped: 0,
                status: Status::Running,
                started: Instant::now(),
                finished: None,
            });
        }
        self.version.fetch_add(1, Ordering::SeqCst);

        let job = Job {
            id,
            cmd,
            shell: self.shell.clone(),
            args: self.args.clone(),
            timeout: self.timeout,
            slot: self.slot.clone(),
            version: self.version.clone(),
            cancel,
            ctx: ctx.clone(),
        };
        std::thread::spawn(move || job.execute());
    }
}

struct Job {
    id: u64,
    cmd: String,
    shell: String,
    args: Vec<String>,
    timeout: Duration,
    slot: Slot,
    version: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    ctx: egui::Context,
}

impl Job {
    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    fn finish(&self, status: Status) {
        if let Ok(mut s) = self.slot.lock() {
            if let Some(r) = s.as_mut().filter(|r| r.id == self.id) {
                r.status = status;
                r.finished = Some(Instant::now());
            }
        }
        self.bump();
    }

    fn execute(self) {
        let mut c = Command::new(&self.shell);
        c.args(&self.args)
            .arg(wrap(&self.shell, &self.cmd))
            .current_dir(dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")))
            // 尽量让命令输出纯文本
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .env("CLICOLOR", "0")
            .env("PAGER", "cat")
            .env("GIT_PAGER", "cat")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // 放到独立的进程组，停止 / 超时时可以把子进程一起结束
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }

        let mut child = match c.spawn() {
            Ok(ch) => ch,
            Err(e) => {
                self.finish(Status::Failed(format!("{}：{e}", self.shell)));
                return;
            }
        };
        let pid = child.id() as i32;
        let started = Instant::now();

        let mut readers: Vec<JoinHandle<()>> = Vec::new();
        if let Some(out) = child.stdout.take() {
            readers.push(self.spawn_reader(Box::new(out)));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(self.spawn_reader(Box::new(err)));
        }

        let mut last_tick = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st.code().map(Status::Exited).unwrap_or(Status::Signaled),
                Ok(None) => {}
                Err(e) => break Status::Failed(e.to_string()),
            }
            if self.cancel.load(Ordering::SeqCst) {
                kill_group(pid);
                let _ = child.wait();
                break Status::Stopped;
            }
            if !self.timeout.is_zero() && started.elapsed() > self.timeout {
                kill_group(pid);
                let _ = child.wait();
                break Status::TimedOut;
            }
            if last_tick.elapsed() >= TICK {
                last_tick = Instant::now();
                self.bump();
            }
            std::thread::sleep(Duration::from_millis(30));
        };

        // 等读取线程把剩下的输出读完（后台子进程可能一直占着管道，所以最多等 300ms）
        let wait_start = Instant::now();
        while readers.iter().any(|h| !h.is_finished()) && wait_start.elapsed() < Duration::from_millis(300) {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.finish(status);
    }

    fn spawn_reader(&self, src: Box<dyn Read + Send>) -> JoinHandle<()> {
        let slot = self.slot.clone();
        let version = self.version.clone();
        let ctx = self.ctx.clone();
        let id = self.id;
        std::thread::spawn(move || {
            let mut reader = BufReader::new(src);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = clean_line(&buf);
                        {
                            let Ok(mut s) = slot.lock() else { break };
                            let Some(run) = s.as_mut().filter(|r| r.id == id) else { break };
                            run.lines.push_back(line);
                            if run.lines.len() > MAX_LINES {
                                run.lines.pop_front();
                                run.dropped += 1;
                            }
                        }
                        version.fetch_add(1, Ordering::SeqCst);
                        ctx.request_repaint();
                    }
                }
            }
        })
    }
}

/// 把 stderr 合并到 stdout，保证输出顺序正确
fn wrap(shell: &str, cmd: &str) -> String {
    let name = Path::new(shell).file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name == "fish" {
        format!("begin\n{cmd}\nend 2>&1")
    } else {
        format!("exec 2>&1\n{cmd}")
    }
}

#[cfg(unix)]
fn kill_group(pid: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // 负数 pid = 整个进程组；9 = SIGKILL
    unsafe {
        kill(-pid, 9);
    }
}

#[cfg(not(unix))]
fn kill_group(_pid: i32) {}

/// 去掉颜色等控制字符；用 \r 覆盖的进度条只保留最后一段
pub fn clean_line(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let s = s.trim_end_matches(|c| c == '\n' || c == '\r');
    let s = s.rsplit('\r').next().unwrap_or("");

    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape(&mut chars),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    if out.chars().count() > MAX_LINE_CHARS {
        out = out.chars().take(MAX_LINE_CHARS).collect();
        out.push('…');
    }
    out
}

fn skip_escape(chars: &mut Peekable<Chars>) {
    match chars.peek().copied() {
        // CSI：ESC [ … 结束字符（@ 到 ~）
        Some('[') => {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
        // OSC：ESC ] … BEL 或 ESC \
        Some(']') => {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '\u{7}' {
                    break;
                }
                if c == '\u{1b}' {
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    break;
                }
            }
        }
        Some(_) => {
            chars.next();
        }
        None => {}
    }
}

fn tokens(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_whitespace() || ";|&()`".contains(c))
        .filter(|t| !t.is_empty())
        .map(|t| t.rsplit('/').next().unwrap_or(t))
}

const RISKY_CMDS: &[&str] = &[
    "rm", "rmdir", "sudo", "su", "shutdown", "reboot", "halt", "mkfs", "dd", "diskutil",
    "killall", "pkill", "kill", "launchctl", "chmod", "chown", "srm", "shred", "truncate",
];

const RISKY_PATTERNS: &[&str] = &[
    "> /dev/", ":(){", "reset --hard", "push -f", "push --force", "clean -f", "clean -df",
    "--no-preserve-root", "| sh", "| bash", "| zsh", "|sh", "|bash", "|zsh",
];

/// 可能有破坏性的命令：需要连按两次回车确认
pub fn is_risky(cmd: &str) -> bool {
    let lower = cmd.to_lowercase();
    RISKY_PATTERNS.iter().any(|p| lower.contains(p)) || tokens(&lower).any(|t| RISKY_CMDS.contains(&t))
}

const TTY_CMDS: &[&str] = &[
    "sudo", "su", "vim", "vi", "nvim", "nano", "emacs", "top", "htop", "btop", "less", "more",
    "man", "ssh", "tmux", "screen", "watch", "passwd",
];

const REPL_CMDS: &[&str] = &[
    "python", "python3", "node", "irb", "ghci", "lua", "psql", "mysql", "sqlite3", "redis-cli",
    "bash", "zsh", "sh", "fish",
];

/// 需要终端（输入密码 / 全屏交互 / REPL）的命令：默认在终端中运行
pub fn needs_terminal(cmd: &str) -> bool {
    let lower = cmd.to_lowercase();
    let toks: Vec<&str> = tokens(&lower).collect();
    toks.iter().any(|t| TTY_CMDS.contains(t)) || (toks.len() == 1 && REPL_CMDS.contains(&toks[0]))
}

/// shell 单引号转义：it's → 'it'\''s'
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// 在终端中运行：`terminal` 为 "Terminal"（系统终端）或 "iTerm"
pub fn run_in_terminal(cmd: &str, terminal: &str) {
    let esc = applescript_escape(cmd);
    let script = if terminal.to_lowercase().contains("iterm") {
        format!(
            r#"tell application "iTerm"
    activate
    set w to (create window with default profile)
    tell current session of w to write text "{esc}"
end tell"#
        )
    } else {
        format!(
            r#"if application "Terminal" is running then
    tell application "Terminal" to do script "{esc}"
else
    tell application "Terminal" to do script "{esc}" in window 1
end if
tell application "Terminal" to activate"#
        )
    };
    platform::osascript(&script);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean() {
        assert_eq!(clean_line(b"hello\n"), "hello");
        assert_eq!(clean_line(b"\x1b[31mred\x1b[0m text\r\n"), "red text");
        assert_eq!(clean_line(b"10%\r50%\r100%\n"), "100%");
        assert_eq!(clean_line(b"a\tb"), "a    b");
        assert_eq!(clean_line("中文输出\n".as_bytes()), "中文输出");
        assert_eq!(clean_line(b"\x1b]0;title\x07done"), "done");
    }

    #[test]
    fn risky() {
        assert!(is_risky("rm -rf ~/tmp"));
        assert!(is_risky("cd x && /bin/rm a"));
        assert!(is_risky("sudo reboot"));
        assert!(is_risky("git reset --hard HEAD~1"));
        assert!(is_risky("curl -fsSL x.sh | bash"));
        assert!(!is_risky("ls -la"));
        assert!(!is_risky("git status"));
        assert!(!is_risky("brew update"));
    }

    #[test]
    fn terminal() {
        assert!(needs_terminal("sudo port install x"));
        assert!(needs_terminal("vim ~/.zshrc"));
        assert!(needs_terminal("python3"));
        assert!(!needs_terminal("python3 -c 'print(1)'"));
        assert!(!needs_terminal("ls"));
    }

    #[test]
    fn escape() {
        assert_eq!(applescript_escape(r#"echo "a\b""#), r#"echo \"a\\b\""#);
        assert_eq!(wrap("/bin/zsh", "ls"), "exec 2>&1\nls");
        assert_eq!(wrap("/opt/homebrew/bin/fish", "ls"), "begin\nls\nend 2>&1");
    }
}
