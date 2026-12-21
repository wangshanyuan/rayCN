//! 全局键盘监听（CGEventTap，只监听、不拦截按键），用于文本片段自动展开；以及模拟按键。
//!
//! - 监听需要「输入监控」权限，模拟按键需要「辅助功能」权限
//! - 自己模拟出来的按键会带上 MAGIC 标记，监听时忽略，避免死循环
//! - 没有权限时每 5 秒重试一次，授权后自动生效

use std::cmp::Reverse;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

pub const KEY_DELETE: u16 = 51;
pub const KEY_V: u16 = 9;
pub const KEY_C: u16 = 8;
pub const KEY_LEFT: u16 = 123;
pub const FLAG_CMD: u64 = 1 << 20;
const FLAG_CTRL: u64 = 1 << 18;

pub const STATE_OFF: u8 = 0;
pub const STATE_NO_PERMISSION: u8 = 1;
pub const STATE_RUNNING: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(STATE_OFF);

/// 自动展开的运行状态（STATE_*）
pub fn state() -> u8 {
    STATE.load(Ordering::SeqCst)
}

/// 自己模拟的按键带上这个值（kCGEventSourceUserData），监听时跳过
const MAGIC: i64 = 0x5241_5943_4E;
const BUFFER_MAX: usize = 64;

struct Tap {
    /// (关键词, 片段内容模板)，按关键词长度从长到短排列
    keywords: Vec<(String, String)>,
    /// 最近输入的字符
    buffer: String,
}

fn tap() -> &'static Mutex<Tap> {
    static T: OnceLock<Mutex<Tap>> = OnceLock::new();
    T.get_or_init(|| {
        Mutex::new(Tap {
            keywords: Vec::new(),
            buffer: String::new(),
        })
    })
}

/// 更新自动展开的关键词列表（片段文件修改后调用）
pub fn set_keywords(mut keywords: Vec<(String, String)>) {
    keywords.sort_by_key(|(k, _)| Reverse(k.chars().count()));
    if let Ok(mut t) = tap().lock() {
        t.keywords = keywords;
        t.buffer.clear();
    }
}

fn clear_buffer() {
    if let Ok(mut t) = tap().lock() {
        t.buffer.clear();
    }
}

fn pop_char() {
    if let Ok(mut t) = tap().lock() {
        t.buffer.pop();
    }
}

/// 收到输入的字符：追加到缓冲区，末尾匹配到关键词就触发展开
fn on_chars(s: &str) {
    let Ok(mut t) = tap().lock() else { return };
    for c in s.chars() {
        if !c.is_control() {
            t.buffer.push(c);
        }
    }
    let n = t.buffer.chars().count();
    if n > BUFFER_MAX {
        let cut: usize = t.buffer.chars().take(n - BUFFER_MAX).map(char::len_utf8).sum();
        t.buffer.drain(..cut);
    }
    let hit = t
        .keywords
        .iter()
        .find(|(k, _)| !k.is_empty() && t.buffer.ends_with(k.as_str()))
        .map(|(k, tpl)| (k.chars().count(), tpl.clone()));
    if let Some((len, tpl)) = hit {
        t.buffer.clear();
        drop(t);
        crate::snippets::auto_expand(tpl, len);
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_ulong, c_void};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::time::Duration;

    use super::*;

    type CallBack = extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

    const HID_TAP: u32 = 0; // kCGHIDEventTap
    const SESSION_TAP: u32 = 1; // kCGSessionEventTap
    const HEAD_INSERT: u32 = 0; // kCGHeadInsertEventTap
    const LISTEN_ONLY: u32 = 1; // kCGEventTapOptionListenOnly

    const EVENT_LEFT_DOWN: u32 = 1;
    const EVENT_RIGHT_DOWN: u32 = 3;
    const EVENT_KEY_DOWN: u32 = 10;
    const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;

    const FIELD_KEYCODE: u32 = 9; // kCGKeyboardEventKeycode
    const FIELD_USER_DATA: u32 = 42; // kCGEventSourceUserData

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: CallBack,
            user_info: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventKeyboardGetUnicodeString(event: *mut c_void, max_len: c_ulong, actual_len: *mut c_ulong, buf: *mut u16);
        fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
        fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
        fn CGEventGetFlags(event: *mut c_void) -> u64;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventCreateKeyboardEvent(source: *mut c_void, keycode: u16, keydown: bool) -> *mut c_void;
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CGRequestListenEventAccess() -> bool;
    }

    #[allow(non_upper_case_globals)]
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
        fn CFRelease(cf: *const c_void);
        static kCFRunLoopCommonModes: *const c_void;
    }

    static TAP_PORT: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

    extern "C" fn callback(_proxy: *mut c_void, etype: u32, event: *mut c_void, _user: *mut c_void) -> *mut c_void {
        unsafe {
            // 回调太慢或用户输入密码时，系统会暂时停用监听，重新启用即可
            if etype == TAP_DISABLED_BY_TIMEOUT || etype == TAP_DISABLED_BY_USER {
                let port = TAP_PORT.load(Ordering::SeqCst);
                if !port.is_null() {
                    CGEventTapEnable(port, true);
                }
                return event;
            }
            if event.is_null() {
                return event;
            }
            // 鼠标点击：光标位置可能变了，清空缓冲区
            if etype != EVENT_KEY_DOWN {
                clear_buffer();
                return event;
            }
            if CGEventGetIntegerValueField(event, FIELD_USER_DATA) == MAGIC {
                return event;
            }
            if CGEventGetFlags(event) & (FLAG_CMD | FLAG_CTRL) != 0 {
                clear_buffer();
                return event;
            }
            let code = CGEventGetIntegerValueField(event, FIELD_KEYCODE) as u16;
            match code {
                // 退格
                51 => pop_char(),
                // 回车、Tab、Esc、向前删除、Home/End/PageUp/PageDown、方向键
                36 | 76 | 48 | 53 | 117 | 115 | 119 | 116 | 121 | 123..=126 => clear_buffer(),
                _ => {
                    let mut buf = [0u16; 8];
                    let mut len: c_ulong = 0;
                    CGEventKeyboardGetUnicodeString(event, buf.len() as c_ulong, &mut len, buf.as_mut_ptr());
                    let n = (len as usize).min(buf.len());
                    if n > 0 {
                        on_chars(&String::from_utf16_lossy(&buf[..n]));
                    }
                }
            }
        }
        event
    }

    /// 启动监听线程（没有权限时每 5 秒重试）
    pub fn start() {
        // 只启动一次
        static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(|| unsafe {
            let mut asked = false;
            loop {
                let mask = (1u64 << EVENT_KEY_DOWN) | (1u64 << EVENT_LEFT_DOWN) | (1u64 << EVENT_RIGHT_DOWN);
                let port = CGEventTapCreate(SESSION_TAP, HEAD_INSERT, LISTEN_ONLY, mask, callback, null_mut());
                if port.is_null() {
                    STATE.store(STATE_NO_PERMISSION, Ordering::SeqCst);
                    if !asked {
                        asked = true;
                        // 弹出「输入监控」授权提示
                        CGRequestListenEventAccess();
                    }
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                TAP_PORT.store(port, Ordering::SeqCst);
                let source = CFMachPortCreateRunLoopSource(null(), port, 0);
                if source.is_null() {
                    STATE.store(STATE_OFF, Ordering::SeqCst);
                    return;
                }
                CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
                CGEventTapEnable(port, true);
                STATE.store(STATE_RUNNING, Ordering::SeqCst);
                CFRunLoopRun();
                STATE.store(STATE_OFF, Ordering::SeqCst);
                return;
            }
        });
    }

    /// 模拟一次按键（按下 + 抬起）。`flags` 为修饰键，0 = 无修饰键
    pub fn post_key(code: u16, flags: u64) {
        unsafe {
            for down in [true, false] {
                let e = CGEventCreateKeyboardEvent(null_mut(), code, down);
                if e.is_null() {
                    return;
                }
                CGEventSetFlags(e, flags);
                CGEventSetIntegerValueField(e, FIELD_USER_DATA, MAGIC);
                CGEventPost(HID_TAP, e);
                CFRelease(e as *const c_void);
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn start() {}
    pub fn post_key(_code: u16, _flags: u64) {}
}

pub use imp::{post_key, start};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_keyword_first() {
        set_keywords(vec![(";d".into(), "A".into()), (";date".into(), "B".into())]);
        let t = tap().lock().unwrap();
        assert_eq!(t.keywords[0].0, ";date");
    }
}
