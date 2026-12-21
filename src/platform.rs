//! 与 macOS 交互：窗口显示 / 隐藏、前台应用、屏幕尺寸、辅助功能权限、剪贴板、执行命令

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// 正在运行的普通应用（有 Dock 图标的）
#[derive(Clone, Debug)]
pub struct RunningApp {
    pub pid: i32,
    pub name: String,
    pub path: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, CStr, CString};
    use std::path::PathBuf;

    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    // NSRect / CGRect（64 位系统上 CGFloat = f64）
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }

    /// 密码管理器等会给剪贴板加上这些类型，表示不应被记录
    const SECRET_TYPES: [&str; 3] = [
        "org.nspasteboard.ConcealedType",
        "org.nspasteboard.TransientType",
        "com.agilebits.onepassword",
    ];

    fn ns_app() -> *mut AnyObject {
        unsafe { msg_send![class!(NSApplication), sharedApplication] }
    }

    /// 设为 Accessory 应用：不显示 Dock 图标、不占菜单栏
    pub fn set_accessory() {
        unsafe {
            // NSApplicationActivationPolicyAccessory = 1
            let _: Bool = msg_send![ns_app(), setActivationPolicy: 1isize];
        }
    }

    /// 隐藏整个应用（窗口对 winit 来说仍是 "可见" 的，这样唤起时不需要重新创建）
    pub fn hide() {
        unsafe {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![ns_app(), hide: nil];
        }
    }

    /// 取消隐藏并激活到最前
    pub fn show() {
        unsafe {
            let app = ns_app();
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![app, unhide: nil];
            let _: () = msg_send![app, activateIgnoringOtherApps: Bool::YES];
        }
    }

    pub fn is_frontmost() -> bool {
        unsafe {
            let app = ns_app();
            let active: Bool = msg_send![app, isActive];
            let hidden: Bool = msg_send![app, isHidden];
            active.as_bool() && !hidden.as_bool()
        }
    }

    /// 当前前台应用的进程号
    pub fn frontmost_pid() -> i32 {
        unsafe {
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            if ws.is_null() {
                return 0;
            }
            let app: *mut AnyObject = msg_send![ws, frontmostApplication];
            if app.is_null() {
                return 0;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            pid
        }
    }

    /// 当前屏幕的可用区域（去掉菜单栏和程序坞），坐标原点在主屏幕左上角，
    /// 与 System Events 的窗口坐标一致。返回 (x, y, 宽, 高)
    pub fn screen_visible_frame() -> Option<(f64, f64, f64, f64)> {
        unsafe {
            let main: *mut AnyObject = msg_send![class!(NSScreen), mainScreen];
            let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
            if main.is_null() || screens.is_null() {
                return None;
            }
            let primary: *mut AnyObject = msg_send![screens, firstObject];
            if primary.is_null() {
                return None;
            }
            let vf: CGRect = msg_send![main, visibleFrame];
            let pf: CGRect = msg_send![primary, frame];
            // Cocoa 坐标原点在左下角，需要翻转
            let top = pf.size.height - (vf.origin.y + vf.size.height);
            Some((vf.origin.x, top, vf.size.width, vf.size.height))
        }
    }

    pub fn ax_trusted() -> bool {
        unsafe { AXIsProcessTrusted() != 0 }
    }

    fn ns_string(s: &str) -> *mut AnyObject {
        let c = CString::new(s.replace('\0', "")).unwrap_or_default();
        unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] }
    }

    fn to_string(s: *mut AnyObject) -> Option<String> {
        if s.is_null() {
            return None;
        }
        unsafe {
            let c: *const c_char = msg_send![s, UTF8String];
            if c.is_null() {
                return None;
            }
            Some(CStr::from_ptr(c).to_string_lossy().into_owned())
        }
    }

    /// 剪贴板里的文件（在访达中复制的文件 / 文件夹）
    pub fn pasteboard_files() -> Vec<PathBuf> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let mut out = Vec::new();
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return out;
            }
            let items: *mut AnyObject = msg_send![pb, pasteboardItems];
            if items.is_null() {
                return out;
            }
            let n: usize = msg_send![items, count];
            let file_type = ns_string("public.file-url");
            for i in 0..n {
                let item: *mut AnyObject = msg_send![items, objectAtIndex: i];
                if item.is_null() {
                    continue;
                }
                let s: *mut AnyObject = msg_send![item, stringForType: file_type];
                if s.is_null() {
                    continue;
                }
                let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: s];
                if url.is_null() {
                    continue;
                }
                // 访达给的可能是 file:///.file/id=… 这种引用 URL，转成真实路径
                let file_url: *mut AnyObject = msg_send![url, filePathURL];
                let u = if file_url.is_null() { url } else { file_url };
                let path: *mut AnyObject = msg_send![u, path];
                if let Some(p) = to_string(path).filter(|p| !p.is_empty()) {
                    out.push(PathBuf::from(p));
                }
            }
            out
        })
    }

    /// 把文件写入剪贴板（之后在访达里 Cmd+V 就是粘贴文件）
    pub fn set_clipboard_files(paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        objc2::rc::autoreleasepool(|_| unsafe {
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return false;
            }
            let arr: *mut AnyObject = msg_send![class!(NSMutableArray), array];
            if arr.is_null() {
                return false;
            }
            for p in paths {
                let s = ns_string(&p.to_string_lossy());
                let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: s];
                if !url.is_null() {
                    let _: () = msg_send![arr, addObject: url];
                }
            }
            let _: isize = msg_send![pb, clearContents];
            let ok: Bool = msg_send![pb, writeObjects: arr];
            ok.as_bool()
        })
    }

    /// 正在运行的普通应用
    pub fn running_apps() -> Vec<super::RunningApp> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let mut out = Vec::new();
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            if ws.is_null() {
                return out;
            }
            let arr: *mut AnyObject = msg_send![ws, runningApplications];
            if arr.is_null() {
                return out;
            }
            let n: usize = msg_send![arr, count];
            for i in 0..n {
                let app: *mut AnyObject = msg_send![arr, objectAtIndex: i];
                if app.is_null() {
                    continue;
                }
                // NSApplicationActivationPolicyRegular = 0
                let policy: isize = msg_send![app, activationPolicy];
                if policy != 0 {
                    continue;
                }
                let pid: i32 = msg_send![app, processIdentifier];
                let name_obj: *mut AnyObject = msg_send![app, localizedName];
                let Some(name) = to_string(name_obj) else { continue };
                let url: *mut AnyObject = msg_send![app, bundleURL];
                let path = if url.is_null() {
                    None
                } else {
                    let p: *mut AnyObject = msg_send![url, path];
                    to_string(p).map(PathBuf::from)
                };
                out.push(super::RunningApp { pid, name, path });
            }
            out
        })
    }

    /// 最前面的应用：(进程号, .app 路径)
    pub fn frontmost_app() -> Option<(i32, PathBuf)> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            if ws.is_null() {
                return None;
            }
            let app: *mut AnyObject = msg_send![ws, frontmostApplication];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            let url: *mut AnyObject = msg_send![app, bundleURL];
            if url.is_null() {
                return None;
            }
            let p: *mut AnyObject = msg_send![url, path];
            to_string(p).map(|s| (pid, PathBuf::from(s)))
        })
    }

    /// 能打开这个文件的应用（第一个是默认应用）
    pub fn apps_for_file(path: &std::path::Path) -> Vec<PathBuf> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let mut out: Vec<PathBuf> = Vec::new();
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            if ws.is_null() {
                return out;
            }
            let s = ns_string(&path.to_string_lossy());
            let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: s];
            if url.is_null() {
                return out;
            }
            let url_path = |u: *mut AnyObject| -> Option<PathBuf> {
                if u.is_null() {
                    return None;
                }
                let p: *mut AnyObject = msg_send![u, path];
                to_string(p).map(PathBuf::from)
            };
            let default: *mut AnyObject = msg_send![ws, URLForApplicationToOpenURL: url];
            if let Some(p) = url_path(default) {
                out.push(p);
            }
            // macOS 12 以上才有这个方法
            let sel = objc2::sel!(URLsForApplicationsToOpenURL:);
            let ok: Bool = msg_send![ws, respondsToSelector: sel];
            if ok.as_bool() {
                let arr: *mut AnyObject = msg_send![ws, URLsForApplicationsToOpenURL: url];
                if !arr.is_null() {
                    let n: usize = msg_send![arr, count];
                    for i in 0..n.min(60) {
                        let u: *mut AnyObject = msg_send![arr, objectAtIndex: i];
                        if let Some(p) = url_path(u) {
                            if !out.contains(&p) {
                                out.push(p);
                            }
                        }
                    }
                }
            }
            out
        })
    }

    /// 激活另一个进程（把它的窗口提到最前面）。进程还没启动好时返回 false
    pub fn activate_pid(pid: i32) -> bool {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
            if app.is_null() {
                return false;
            }
            let launched: Bool = msg_send![app, isFinishedLaunching];
            if !launched.as_bool() {
                return false;
            }
            // macOS 14 起是「协作式激活」：当前应用要先把激活权让给对方
            let me = ns_app();
            let sel = objc2::sel!(yieldActivationToApplication:);
            let can_yield: Bool = msg_send![me, respondsToSelector: sel];
            if can_yield.as_bool() {
                let _: () = msg_send![me, yieldActivationToApplication: app];
            }
            // NSApplicationActivateIgnoringOtherApps = 1 << 1
            let ok: Bool = msg_send![app, activateWithOptions: 2usize];
            ok.as_bool()
        }
    }

    /// 系统当前是不是深色外观
    pub fn system_is_dark() -> bool {
        objc2::rc::autoreleasepool(|_| unsafe {
            let app = ns_app();
            let sel = objc2::sel!(effectiveAppearance);
            let ok: Bool = msg_send![app, respondsToSelector: sel];
            if ok.as_bool() {
                let ap: *mut AnyObject = msg_send![app, effectiveAppearance];
                if !ap.is_null() {
                    let name: *mut AnyObject = msg_send![ap, name];
                    if let Some(n) = to_string(name) {
                        return n.contains("Dark");
                    }
                }
            }
            // 后备：全局设置 AppleInterfaceStyle，深色时是 "Dark"
            let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
            if defaults.is_null() {
                return false;
            }
            let key = ns_string("AppleInterfaceStyle");
            let v: *mut AnyObject = msg_send![defaults, stringForKey: key];
            to_string(v).map(|s| s.contains("Dark")).unwrap_or(false)
        })
    }

    /// 隐藏应用（相当于 Cmd+H）
    pub fn hide_app(pid: i32) -> bool {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
            if app.is_null() {
                return false;
            }
            let ok: Bool = msg_send![app, hide];
            ok.as_bool()
        }
    }

    /// 退出应用；`force` = 强制退出
    pub fn terminate_app(pid: i32, force: bool) -> bool {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
            if app.is_null() {
                return false;
            }
            let ok: Bool = if force {
                msg_send![app, forceTerminate]
            } else {
                msg_send![app, terminate]
            };
            ok.as_bool()
        }
    }

    /// 写入文本，并标记为「临时内容」（org.nspasteboard.TransientType），
    /// 这样 RayCN 自己和其他剪贴板工具都不会把它记进历史
    pub fn set_clipboard_transient(text: &str) -> bool {
        objc2::rc::autoreleasepool(|_| unsafe {
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return false;
            }
            let _: isize = msg_send![pb, clearContents];
            let value = ns_string(text);
            let text_type = ns_string("public.utf8-plain-text");
            let ok: Bool = msg_send![pb, setString: value, forType: text_type];
            let marker = ns_string("");
            let transient = ns_string("org.nspasteboard.TransientType");
            let _: Bool = msg_send![pb, setString: marker, forType: transient];
            ok.as_bool()
        })
    }

    /// (剪贴板变化计数, 是否为敏感内容)
    pub fn pasteboard_state() -> (isize, bool) {
        objc2::rc::autoreleasepool(|_| unsafe {
            let pb: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb.is_null() {
                return (0, false);
            }
            let count: isize = msg_send![pb, changeCount];
            let types: *mut AnyObject = msg_send![pb, types];
            let mut secret = false;
            if !types.is_null() {
                for t in SECRET_TYPES {
                    let Ok(c) = CString::new(t) else { continue };
                    let s: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()];
                    if s.is_null() {
                        continue;
                    }
                    let has: Bool = msg_send![types, containsObject: s];
                    if has.as_bool() {
                        secret = true;
                        break;
                    }
                }
            }
            (count, secret)
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn set_accessory() {}
    pub fn hide() {}
    pub fn show() {}
    pub fn is_frontmost() -> bool {
        true
    }
    pub fn frontmost_pid() -> i32 {
        0
    }
    pub fn screen_visible_frame() -> Option<(f64, f64, f64, f64)> {
        None
    }
    pub fn ax_trusted() -> bool {
        false
    }
    pub fn pasteboard_state() -> (isize, bool) {
        (0, false)
    }
    pub fn set_clipboard_transient(text: &str) -> bool {
        arboard::Clipboard::new()
            .and_then(|mut cb| cb.set_text(text.to_string()))
            .is_ok()
    }
    pub fn pasteboard_files() -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    pub fn set_clipboard_files(_paths: &[std::path::PathBuf]) -> bool {
        false
    }
    pub fn running_apps() -> Vec<super::RunningApp> {
        Vec::new()
    }
    pub fn terminate_app(_pid: i32, _force: bool) -> bool {
        false
    }
    pub fn frontmost_app() -> Option<(i32, std::path::PathBuf)> {
        None
    }
    pub fn hide_app(_pid: i32) -> bool {
        false
    }
    pub fn apps_for_file(_path: &std::path::Path) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    pub fn activate_pid(_pid: i32) -> bool {
        false
    }
    pub fn system_is_dark() -> bool {
        true
    }
}

pub use imp::{
    activate_pid, apps_for_file, ax_trusted, frontmost_app, system_is_dark, frontmost_pid, hide, hide_app, is_frontmost, running_apps, screen_visible_frame,
    set_accessory, show, terminate_app,
};

// ───────────────────────── 剪贴板 ─────────────────────────
//
// macOS 的剪贴板（NSPasteboard）不能同时被多个线程访问，否则偶尔会崩溃。
// RayCN 有好几个线程会用到剪贴板（剪贴板历史监听、插入片段、翻译选中文本、界面线程），
// 所以所有访问都要经过下面这些函数，用同一把锁排队。这些函数之间不会互相调用，不会死锁。

static PASTEBOARD: Mutex<()> = Mutex::new(());

fn pb_lock() -> MutexGuard<'static, ()> {
    PASTEBOARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// (剪贴板变化计数, 是否为敏感内容)
pub fn pasteboard_state() -> (isize, bool) {
    let _g = pb_lock();
    imp::pasteboard_state()
}

/// 剪贴板里的文件（在访达中复制的文件 / 文件夹）
pub fn pasteboard_files() -> Vec<PathBuf> {
    let _g = pb_lock();
    imp::pasteboard_files()
}

/// 把文件写入剪贴板
pub fn set_clipboard_files(paths: &[PathBuf]) -> bool {
    let _g = pb_lock();
    imp::set_clipboard_files(paths)
}

/// 写入文本并标记为临时内容（不会被记进剪贴板历史）
pub fn set_clipboard_transient(text: &str) -> bool {
    let _g = pb_lock();
    imp::set_clipboard_transient(text)
}

/// 读取剪贴板里的文本
pub fn read_text() -> Option<String> {
    let _g = pb_lock();
    arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok())
}

/// 读取剪贴板里的图片：(宽, 高, RGBA 像素)
pub fn read_image() -> Option<(usize, usize, Vec<u8>)> {
    let _g = pb_lock();
    let img = arboard::Clipboard::new().ok()?.get_image().ok()?;
    Some((img.width, img.height, img.bytes.into_owned()))
}

/// 把图片写入剪贴板（RGBA 像素）
pub fn write_image(width: usize, height: usize, rgba: Vec<u8>) -> Result<(), String> {
    let _g = pb_lock();
    let data = arboard::ImageData {
        width,
        height,
        bytes: std::borrow::Cow::Owned(rgba),
    };
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_image(data))
        .map_err(|e| e.to_string())
}

fn spawn(mut cmd: Command) {
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.spawn() {
        // 后台等待子进程退出，避免僵尸进程
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("执行命令失败：{e}"),
    }
}

pub fn open_path(p: &Path) {
    let mut c = Command::new("open");
    c.arg(p);
    spawn(c);
}

pub fn reveal(p: &Path) {
    let mut c = Command::new("open");
    c.arg("-R").arg(p);
    spawn(c);
}

/// 快速预览（和访达里按空格一样），返回预览进程的进程号。
/// 预览窗口要靠 activate_pid 激活到最前面（见 app.rs 里的 start_quick_look）
pub fn quick_look(p: &Path) -> Option<i32> {
    // 同一时间只保留一个预览：先关掉上一个还开着的
    close_quick_look();
    let child = Command::new("qlmanage")
        .arg("-p")
        .arg(p)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pid = child.id() as i32;
    let slot = Arc::new(Mutex::new(Some(child)));
    if let Ok(mut g) = PREVIEW.lock() {
        *g = Some(slot.clone());
    }
    // 后台等待退出（关掉预览窗口后 qlmanage 会自己退出），避免僵尸进程
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(300));
        let Ok(mut g) = slot.lock() else { break };
        match g.as_mut().map(|c| c.try_wait()) {
            Some(Ok(None)) => continue,
            _ => {
                *g = None;
                break;
            }
        }
    });
    Some(pid)
}

/// 正在显示的快速预览进程
static PREVIEW: Mutex<Option<Arc<Mutex<Option<Child>>>>> = Mutex::new(None);

/// 关掉快速预览（RayCN 退出时也会调用）
pub fn close_quick_look() {
    let slot = PREVIEW.lock().ok().and_then(|mut g| g.take());
    if let Some(slot) = slot {
        if let Ok(mut g) = slot.lock() {
            if let Some(mut c) = g.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

/// 激活失败时的后备方法：用 System Events 把进程提到最前面
pub fn bring_to_front_later(pid: i32) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        osascript(&format!(
            "tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true"
        ));
    });
}

pub fn open_url(url: &str) {
    let mut c = Command::new("open");
    c.arg(url);
    spawn(c);
}

pub fn osascript(script: &str) {
    let mut c = Command::new("osascript");
    c.arg("-e").arg(script);
    spawn(c);
}

pub fn exec(program: &str, args: &[String]) {
    let mut c = Command::new(program);
    c.args(args);
    spawn(c);
}

pub fn copy_text(text: &str) -> bool {
    let _g = pb_lock();
    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text.to_string()))
        .is_ok()
}

/// 等前一个应用回到前台后，模拟 Cmd+V 粘贴
pub fn paste_later(delay: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        osascript(r#"tell application "System Events" to keystroke "v" using command down"#);
    });
}

/// 系统通知（窗口已经隐藏时用来提示结果）
pub fn notify(title: &str, message: &str) {
    let esc = |t: &str| t.replace('\\', "\\\\").replace('"', "\\\"");
    osascript(&format!(r#"display notification "{}" with title "{}""#, esc(message), esc(title)));
}

/// 保持唤醒（阻止睡眠）：后台运行 caffeinate，RayCN 退出时自动结束
static CAFFEINATE: Mutex<Option<Child>> = Mutex::new(None);

pub fn set_caffeinate(on: bool) -> Result<(), String> {
    let mut g = CAFFEINATE.lock().map_err(|_| "内部错误".to_string())?;
    if let Some(mut c) = g.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    if on {
        let child = Command::new("caffeinate")
            .args(["-dimsu", "-w", &std::process::id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法启动 caffeinate：{e}"))?;
        *g = Some(child);
    }
    Ok(())
}

// ───────────────────────── Emoji 渲染 ─────────────────────────
//
// 界面库自带的 Emoji 字体是黑白的，而且很多新 Emoji、组合 Emoji（👨‍👩‍👧、国旗、肤色）显示成方框。
// 这里用 macOS 的 Apple Color Emoji 字体通过 CoreText 画成彩色图片，再当作图标显示。

#[cfg(target_os = "macos")]
mod emoji_render {
    use std::ffi::c_void;
    use std::ptr::null;

    type Ref = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeDictionaryKeyCallBacks: [usize; 6];
        static kCFTypeDictionaryValueCallBacks: [usize; 5];
        fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Ref;
        fn CFDictionaryCreate(alloc: Ref, keys: *const Ref, values: *const Ref, n: isize, kcb: *const c_void, vcb: *const c_void) -> Ref;
        fn CFAttributedStringCreate(alloc: Ref, s: Ref, attrs: Ref) -> Ref;
        fn CFRelease(r: Ref);
    }

    #[link(name = "CoreText", kind = "framework")]
    extern "C" {
        static kCTFontAttributeName: Ref;
        fn CTFontCreateWithName(name: Ref, size: f64, matrix: *const c_void) -> Ref;
        fn CTLineCreateWithAttributedString(s: Ref) -> Ref;
        fn CTLineGetTypographicBounds(line: Ref, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64;
        fn CTLineDraw(line: Ref, ctx: *mut c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(cs: *mut c_void);
        fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bpc: usize, bpr: usize, cs: *mut c_void, info: u32) -> *mut c_void;
        fn CGContextRelease(c: *mut c_void);
        fn CGContextSetTextPosition(c: *mut c_void, x: f64, y: f64);
    }

    const UTF8: u32 = 0x0800_0100;
    /// kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big → 内存里是 RGBA
    const RGBA_PREMULTIPLIED: u32 = 1 | (4 << 12);

    fn cfstr(s: &str) -> Ref {
        unsafe { CFStringCreateWithBytes(null(), s.as_ptr(), s.len() as isize, UTF8, 0) }
    }

    /// 返回 (宽, 高, 预乘透明度的 RGBA 像素)，已经裁掉四周的透明边
    pub fn render(text: &str, px: f64) -> Option<(usize, usize, Vec<u8>)> {
        if text.is_empty() {
            return None;
        }
        unsafe {
            let name = cfstr("AppleColorEmoji");
            let font = CTFontCreateWithName(name, px, null());
            CFRelease(name);
            if font.is_null() {
                return None;
            }
            let keys = [kCTFontAttributeName];
            let values = [font];
            let attrs = CFDictionaryCreate(
                null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                kCFTypeDictionaryKeyCallBacks.as_ptr() as *const c_void,
                kCFTypeDictionaryValueCallBacks.as_ptr() as *const c_void,
            );
            let s = cfstr(text);
            let astr = CFAttributedStringCreate(null(), s, attrs);
            CFRelease(s);
            CFRelease(attrs);
            CFRelease(font);
            if astr.is_null() {
                return None;
            }
            let line = CTLineCreateWithAttributedString(astr);
            CFRelease(astr);
            if line.is_null() {
                return None;
            }
            let (mut asc, mut desc, mut lead) = (0.0f64, 0.0f64, 0.0f64);
            let width = CTLineGetTypographicBounds(line, &mut asc, &mut desc, &mut lead);
            let pad = 4usize;
            let w = (width.ceil() as usize).clamp(1, 1024) + pad * 2;
            let h = ((asc + desc).ceil() as usize).clamp(1, 1024) + pad * 2;
            let mut buf = vec![0u8; w * h * 4];
            let cs = CGColorSpaceCreateDeviceRGB();
            let ctx = CGBitmapContextCreate(buf.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, cs, RGBA_PREMULTIPLIED);
            CGColorSpaceRelease(cs);
            if ctx.is_null() {
                CFRelease(line);
                return None;
            }
            CGContextSetTextPosition(ctx, pad as f64, desc + pad as f64);
            CTLineDraw(line, ctx);
            CGContextRelease(ctx);
            CFRelease(line);
            crop(&buf, w, h)
        }
    }

    /// 裁掉透明边；完全透明（字体里没有这个字）返回 None
    fn crop(buf: &[u8], w: usize, h: usize) -> Option<(usize, usize, Vec<u8>)> {
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                if buf[(y * w + x) * 4 + 3] > 8 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        if x0 > x1 || y0 > y1 {
            return None;
        }
        let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
        let mut out = Vec::with_capacity(cw * ch * 4);
        for y in y0..=y1 {
            let start = (y * w + x0) * 4;
            out.extend_from_slice(&buf[start..start + cw * 4]);
        }
        Some((cw, ch, out))
    }
}

/// 在主线程执行（窗口显示 / 隐藏等 AppKit 操作只能在主线程做，在其他线程调用会直接崩溃）。
/// 用 libdispatch 的主队列，eframe 的事件循环会处理它
pub fn run_on_main(f: impl FnOnce() + Send + 'static) {
    #[cfg(target_os = "macos")]
    {
        main_queue::run(Box::new(f));
    }
    #[cfg(not(target_os = "macos"))]
    {
        f();
    }
}

#[cfg(target_os = "macos")]
mod main_queue {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct DispatchQueue {
        _private: [u8; 0],
    }

    type Job = Box<dyn FnOnce() + Send>;

    // libdispatch 属于 libSystem，默认就会链接
    extern "C" {
        static _dispatch_main_q: DispatchQueue;
        fn dispatch_async_f(queue: *const DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
    }

    extern "C" fn trampoline(ctx: *mut c_void) {
        let job: Box<Job> = unsafe { Box::from_raw(ctx as *mut Job) };
        // 不能让 panic 穿过 C 回调
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || job()));
    }

    pub fn run(job: Job) {
        let ctx = Box::into_raw(Box::new(job)) as *mut c_void;
        unsafe { dispatch_async_f(&_dispatch_main_q, ctx, trampoline) }
    }
}

/// 用系统彩色 Emoji 字体把文字画成图片：(宽, 高, 预乘透明度的 RGBA)
pub fn render_emoji(text: &str, px: f64) -> Option<(usize, usize, Vec<u8>)> {
    #[cfg(target_os = "macos")]
    {
        emoji_render::render(text, px)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (text, px);
        None
    }
}
