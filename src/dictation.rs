//! 听写：调用随 RayCN 一起编译的 raycn-dictate（Swift，macOS Speech 框架），
//! 优先使用本地离线语音识别，识别结果实时显示在 RayCN 里，说完停顿自动结束。
//!
//! 另外提供「系统听写」：在前一个应用里直接启动 macOS 自带的听写（编辑 → 开始听写）。

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use serde_json::Value;

use crate::platform;

const HELPER: &str = "raycn-dictate";
pub const MIC_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
pub const SPEECH_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition";

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Starting,
    Listening,
    Finishing,
    Done,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct View {
    pub phase: Phase,
    pub text: String,
    pub on_device: bool,
}

struct Inner {
    run: u64,
    view: View,
}

pub struct Dictation {
    inner: Arc<Mutex<Inner>>,
    version: Arc<AtomicU64>,
    stdin: Option<ChildStdin>,
    /// (运行编号, 子进程)
    child: Arc<Mutex<Option<(u64, Child)>>>,
    run: u64,
}

/// 查找听写组件：先找和 RayCN 放在一起的（打包后的 .app、target/release），再找编译时生成的
pub fn helper_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join(HELPER);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let built = option_env!("RAYCN_DICTATE_HELPER").unwrap_or("");
    if !built.is_empty() {
        let p = PathBuf::from(built);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

impl Dictation {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                run: 0,
                view: View {
                    phase: Phase::Idle,
                    text: String::new(),
                    on_device: false,
                },
            })),
            version: Arc::new(AtomicU64::new(0)),
            stdin: None,
            child: Arc::new(Mutex::new(None)),
            run: 0,
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn view(&self) -> View {
        self.inner
            .lock()
            .map(|g| g.view.clone())
            .unwrap_or(View {
                phase: Phase::Idle,
                text: String::new(),
                on_device: false,
            })
    }

    pub fn is_active(&self) -> bool {
        matches!(self.view().phase, Phase::Starting | Phase::Listening | Phase::Finishing)
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    pub fn start(
        &mut self,
        locale: &str,
        on_device_only: bool,
        silence_secs: f32,
        max_secs: u32,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        self.cancel();
        let path = helper_path().ok_or_else(|| {
            "听写组件没有编译出来：需要 Xcode 命令行工具（终端运行 xcode-select --install），装好后重新 cargo build".to_string()
        })?;

        let locale = if locale.trim().is_empty() { "zh-CN" } else { locale.trim() };
        let mut child = Command::new(&path)
            .arg(locale)
            .arg(if on_device_only { "1" } else { "0" })
            .arg(format!("{}", silence_secs.max(0.0)))
            .arg(format!("{}", max_secs.max(5)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法启动听写组件：{e}"))?;
        let stdout = child.stdout.take().ok_or("无法读取听写组件的输出")?;
        self.stdin = child.stdin.take();

        self.run += 1;
        let run = self.run;
        if let Ok(mut g) = self.inner.lock() {
            g.run = run;
            g.view = View {
                phase: Phase::Starting,
                text: String::new(),
                on_device: false,
            };
        }
        if let Ok(mut c) = self.child.lock() {
            *c = Some((run, child));
        }
        self.bump();

        let inner = self.inner.clone();
        let version = self.version.clone();
        let child_slot = self.child.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let set = |f: &dyn Fn(&mut View)| {
                if let Ok(mut g) = inner.lock() {
                    if g.run == run {
                        f(&mut g.view);
                    }
                }
                version.fetch_add(1, Ordering::SeqCst);
                ctx.request_repaint();
            };

            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let text = v["text"].as_str().unwrap_or("").to_string();
                match v["type"].as_str().unwrap_or("") {
                    "ready" => {
                        let od = v["onDevice"].as_bool().unwrap_or(false);
                        set(&|w: &mut View| {
                            w.phase = Phase::Listening;
                            w.on_device = od;
                        });
                    }
                    "partial" => set(&|w: &mut View| w.text = text.clone()),
                    "ending" => set(&|w: &mut View| w.phase = Phase::Finishing),
                    "final" => set(&|w: &mut View| {
                        if !text.is_empty() {
                            w.text = text.clone();
                        }
                        w.phase = Phase::Done;
                    }),
                    "error" => {
                        let msg = v["message"].as_str().unwrap_or("未知错误").to_string();
                        set(&|w: &mut View| w.phase = Phase::Error(msg.clone()));
                    }
                    _ => {}
                }
            }

            // 进程结束
            set(&|w: &mut View| {
                if matches!(w.phase, Phase::Starting | Phase::Listening | Phase::Finishing) {
                    w.phase = if w.text.is_empty() {
                        Phase::Error("听写组件意外退出（可能是权限被拒绝）".into())
                    } else {
                        Phase::Done
                    };
                }
            });
            if let Ok(mut c) = child_slot.lock() {
                if c.as_ref().map(|(r, _)| *r == run).unwrap_or(false) {
                    if let Some((_, mut ch)) = c.take() {
                        let _ = ch.wait();
                    }
                }
            }
        });
        Ok(())
    }

    /// 结束录音，等待最终识别结果
    pub fn stop(&mut self) {
        if let Some(s) = self.stdin.as_mut() {
            let _ = writeln!(s, "stop");
            let _ = s.flush();
        }
        if let Ok(mut g) = self.inner.lock() {
            if matches!(g.view.phase, Phase::Starting | Phase::Listening) {
                g.view.phase = Phase::Finishing;
            }
        }
        self.bump();
    }

    /// 直接取消（关闭麦克风，不要结果）
    pub fn cancel(&mut self) {
        if let Some(mut s) = self.stdin.take() {
            let _ = writeln!(s, "cancel");
        }
        if let Ok(mut c) = self.child.lock() {
            if let Some((_, mut ch)) = c.take() {
                let _ = ch.kill();
                let _ = ch.wait();
            }
        }
        if let Ok(mut g) = self.inner.lock() {
            if matches!(g.view.phase, Phase::Starting | Phase::Listening | Phase::Finishing) {
                g.view.phase = Phase::Idle;
            }
        }
        self.bump();
    }
}

/// 在前一个应用里启动 macOS 自带的听写（点击「编辑 → 开始听写」菜单，需要辅助功能权限）
pub fn system_dictation_later(delay: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        platform::osascript(
            r#"tell application "System Events"
    set p to first application process whose frontmost is true
    repeat with mbName in {"编辑", "Edit"}
        try
            set m to menu 1 of menu bar item (mbName as text) of menu bar 1 of p
            repeat with mi in (menu items of m)
                try
                    set n to name of mi as text
                    if n starts with "开始听写" or n starts with "Start Dictation" then
                        click mi
                        return
                    end if
                end try
            end repeat
        end try
    end repeat
end tell"#,
        );
    });
}
