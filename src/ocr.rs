//! 截图识别文字（OCR）和截图翻译
//!
//! - 截图：系统自带的 `screencapture -i`（拖动框选区域，按空格切换成选窗口，Esc 取消），截图保存在
//!   ~/Library/Caches/raycast-cn/screenshots，只保留最近 30 张
//! - 识别：Apple Vision 框架的 VNRecognizeTextRequest，在本机识别，不联网；支持简体 / 繁体中文、英文，
//!   macOS 13 以上还支持日文、韩文等
//! - 排版：Vision 按行返回文字片段，这里把同一行的片段合并，段落之间空一行

use std::cmp::Ordering as CmpOrdering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;

/// 系统设置 → 隐私与安全性 → 屏幕录制
pub const SCREEN_CAPTURE_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// 设置里可以选的识别语言（Vision 的语言代码, 名称）
pub const LANGUAGES: &[(&str, &str)] = &[
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁体中文"),
    ("en-US", "英语"),
    ("ja-JP", "日语"),
    ("ko-KR", "韩语"),
    ("fr-FR", "法语"),
    ("de-DE", "德语"),
    ("es-ES", "西班牙语"),
    ("ru-RU", "俄语"),
    ("it-IT", "意大利语"),
    ("pt-BR", "葡萄牙语"),
];

pub fn default_languages() -> Vec<String> {
    vec!["zh-Hans".into(), "zh-Hant".into(), "en-US".into()]
}

const KEEP_SCREENSHOTS: usize = 30;

/// 识别出来的一个文字片段（像素坐标，原点在左上角）
#[derive(Clone, Debug)]
pub struct Frag {
    pub text: String,
    pub x0: f32,
    pub x1: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Clone, Debug)]
pub struct OcrResult {
    /// 每一行；空字符串 = 段落之间的空行
    pub lines: Vec<String>,
    /// 全部文字（行之间用换行连接）
    pub text: String,
    pub elapsed: Duration,
}

// ───────────────────────── 排版 ─────────────────────────

pub fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' |
        '\u{3000}'..='\u{303F}' | '\u{3040}'..='\u{30FF}' | '\u{AC00}'..='\u{D7AF}' | '\u{FF00}'..='\u{FFEF}')
}

fn center(f: &Frag) -> f32 {
    (f.top + f.bottom) / 2.0
}

fn span(row: &[Frag]) -> (f32, f32) {
    let top = row.iter().map(|f| f.top).fold(f32::MAX, f32::min);
    let bottom = row.iter().map(|f| f.bottom).fold(f32::MIN, f32::max);
    (top, bottom)
}

/// 把片段排成行：同一行（垂直方向重叠一半以上）的片段从左到右合并；行距明显变大的地方空一行
pub fn assemble(mut frags: Vec<Frag>) -> Vec<String> {
    frags.retain(|f| !f.text.trim().is_empty() && f.bottom > f.top);
    if frags.is_empty() {
        return Vec::new();
    }
    frags.sort_by(|a, b| center(a).partial_cmp(&center(b)).unwrap_or(CmpOrdering::Equal));

    let mut rows: Vec<Vec<Frag>> = Vec::new();
    for f in frags {
        let same_row = rows.last().is_some_and(|row| {
            let (top, bottom) = span(row);
            let overlap = f.bottom.min(bottom) - f.top.max(top);
            overlap > 0.5 * (f.bottom - f.top).min(bottom - top)
        });
        match rows.last_mut() {
            Some(row) if same_row => row.push(f),
            _ => rows.push(vec![f]),
        }
    }

    let mut heights: Vec<f32> = rows.iter().map(|r| {
        let (t, b) = span(r);
        b - t
    }).collect();
    heights.sort_by(|a, b| a.partial_cmp(b).unwrap_or(CmpOrdering::Equal));
    let median = heights[heights.len() / 2].max(1.0);

    let mut out = Vec::new();
    let mut prev_bottom: Option<f32> = None;
    for mut row in rows {
        row.sort_by(|a, b| a.x0.partial_cmp(&b.x0).unwrap_or(CmpOrdering::Equal));
        let (top, bottom) = span(&row);
        let h = (bottom - top).max(1.0);
        if let Some(pb) = prev_bottom {
            if top - pb > 0.9 * median {
                out.push(String::new());
            }
        }
        let mut line = String::new();
        let mut prev_x1: Option<f32> = None;
        for f in &row {
            let text = f.text.trim();
            if let Some(px1) = prev_x1 {
                let gap = f.x0 - px1;
                let cjk = line.chars().last().is_some_and(is_cjk) && text.chars().next().is_some_and(is_cjk);
                if gap > 1.5 * h {
                    // 分栏 / 表格：隔开一些
                    line.push_str("    ");
                } else if !(cjk && gap < 0.6 * h) {
                    line.push(' ');
                }
            }
            line.push_str(text);
            prev_x1 = Some(f.x1);
        }
        out.push(line);
        prev_bottom = Some(bottom);
    }
    out
}

/// 去掉段落里的换行（截图里自动折行的文字），段落之间保留换行
pub fn merge_paragraphs(lines: &[String]) -> String {
    let mut paras: Vec<String> = Vec::new();
    let mut cur = String::new();
    for l in lines {
        let t = l.trim();
        if t.is_empty() {
            if !cur.is_empty() {
                paras.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if let (Some(a), Some(b)) = (cur.chars().last(), t.chars().next()) {
            if a == '-' && b.is_lowercase() {
                // 英文单词被折成两行：inter- / national
                cur.pop();
            } else if !(is_cjk(a) || is_cjk(b)) {
                cur.push(' ');
            }
        }
        cur.push_str(t);
    }
    if !cur.is_empty() {
        paras.push(cur);
    }
    paras.join("\n")
}

// ───────────────────────── 截图 ─────────────────────────

pub fn screenshot_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("raycast-cn")
        .join("screenshots")
}

/// 只保留最近的几张
fn cleanup(dir: &Path, keep: usize) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("png"))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH), e.path()))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in files.into_iter().skip(keep) {
        let _ = fs::remove_file(p);
    }
}

fn new_image_path(prefix: &str) -> Result<PathBuf, String> {
    let dir = screenshot_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建截图目录：{e}"))?;
    cleanup(&dir, KEEP_SCREENSHOTS);
    Ok(dir.join(format!("{prefix}-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S-%3f"))))
}

/// 让用户框选屏幕区域截图；按 Esc 取消时返回 Ok(None)
pub fn capture() -> Result<Option<PathBuf>, String> {
    let path = new_image_path("截图")?;
    Command::new("/usr/sbin/screencapture")
        // -i 交互框选（空格切换成选窗口） -x 不播放声音 -o 选窗口时不要阴影
        .args(["-i", "-x", "-o"])
        .arg(&path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("无法启动截图：{e}"))?;
    Ok(fs::metadata(&path).ok().filter(|m| m.len() > 0).map(|_| path))
}

/// 把剪贴板里的图片（RGBA）存成 PNG，用来识别
pub fn save_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<PathBuf, String> {
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return Err("剪贴板里的图片格式不对".into());
    }
    let path = new_image_path("剪贴板")?;
    image::save_buffer_with_format(&path, rgba, width, height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|e| format!("无法保存图片：{e}"))?;
    Ok(path)
}

/// 可以识别文字的图片
pub fn is_image_path(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "heic" | "heif" | "gif" | "bmp" | "tif" | "tiff" | "webp")
}

/// 有没有「屏幕录制」权限（没有的话截到的只有桌面背景和菜单栏）。结果缓存 2 秒，设置窗口每帧调用也没关系
pub fn screen_capture_allowed() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if let Ok(g) = LAST.lock() {
        if let Some((at, ok)) = *g {
            if at.elapsed() < Duration::from_secs(2) {
                return ok;
            }
        }
    }
    let ok = imp::screen_capture_allowed();
    if let Ok(mut g) = LAST.lock() {
        *g = Some((Instant::now(), ok));
    }
    ok
}

// ───────────────────────── 识别 ─────────────────────────

/// 识别图片里的文字
pub fn recognize_file(path: &Path, langs: &[String]) -> Result<OcrResult, String> {
    let start = Instant::now();
    if !path.exists() {
        return Err("图片不存在".into());
    }
    // 只用来换算坐标；读不出尺寸（heic 等）时按正方形算，只影响排版
    let (w, h) = image::image_dimensions(path).map(|(w, h)| (w as f32, h as f32)).unwrap_or((1000.0, 1000.0));
    let frags = imp::recognize(path, langs, w, h)?;
    let lines = assemble(frags);
    let text = lines.join("\n").trim().to_string();
    Ok(OcrResult {
        lines,
        text,
        elapsed: start.elapsed(),
    })
}

/// 在后台识别，结果通过 take 取
pub struct OcrRunner {
    gen: Arc<AtomicU64>,
    slot: Arc<Mutex<Option<(u64, Result<OcrResult, String>)>>>,
    version: Arc<AtomicU64>,
}

impl OcrRunner {
    pub fn new() -> Self {
        Self {
            gen: Arc::new(AtomicU64::new(0)),
            slot: Arc::new(Mutex::new(None)),
            version: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    /// 开始识别，返回任务编号（新任务开始后，旧任务的结果会被丢掉）
    pub fn start(&self, path: PathBuf, langs: Vec<String>, ctx: &egui::Context) -> u64 {
        let id = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let gen = self.gen.clone();
        let slot = self.slot.clone();
        let version = self.version.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = recognize_file(&path, &langs);
            if gen.load(Ordering::SeqCst) != id {
                return;
            }
            if let Ok(mut g) = slot.lock() {
                *g = Some((id, r));
            }
            version.fetch_add(1, Ordering::SeqCst);
            ctx.request_repaint();
        });
        id
    }

    pub fn take(&self, id: u64) -> Option<Result<OcrResult, String>> {
        let mut g = self.slot.lock().ok()?;
        if g.as_ref().is_some_and(|(i, _)| *i == id) {
            g.take().map(|(_, r)| r)
        } else {
            None
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, CStr, CString};
    use std::path::Path;
    use std::ptr::null_mut;

    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{class, msg_send};

    use super::Frag;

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

    // 链接 Vision 框架，运行时才能找到 VNRecognizeTextRequest 等类
    #[link(name = "Vision", kind = "framework")]
    extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
    }

    pub fn screen_capture_allowed() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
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

    pub fn recognize(path: &Path, langs: &[String], w: f32, h: f32) -> Result<Vec<Frag>, String> {
        match run(path, langs, w, h) {
            // 旧系统不支持某些语言（或语言组合）时，退回简体中文 + 英文
            Err(e) if !(langs.len() == 2 && langs[0] == "zh-Hans" && langs[1] == "en-US") => {
                let fallback = ["zh-Hans".to_string(), "en-US".to_string()];
                run(path, &fallback, w, h).map_err(|_| e)
            }
            r => r,
        }
    }

    fn run(path: &Path, langs: &[String], w: f32, h: f32) -> Result<Vec<Frag>, String> {
        let req_cls = AnyClass::get("VNRecognizeTextRequest").ok_or("这台 Mac 不支持文字识别（需要 macOS 10.15 以上）")?;
        let handler_cls = AnyClass::get("VNImageRequestHandler").ok_or("这台 Mac 不支持文字识别（需要 macOS 10.15 以上）")?;
        objc2::rc::autoreleasepool(|_| unsafe {
            let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: ns_string(&path.to_string_lossy())];
            if url.is_null() {
                return Err("图片路径无效".to_string());
            }
            let opts: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
            let handler: *mut AnyObject = msg_send![handler_cls, alloc];
            let handler: *mut AnyObject = msg_send![handler, initWithURL: url, options: opts];
            if handler.is_null() {
                return Err("无法读取图片".to_string());
            }
            let req: *mut AnyObject = msg_send![req_cls, new];
            if req.is_null() {
                let _: () = msg_send![handler, release];
                return Err("无法创建识别请求".to_string());
            }
            // VNRequestTextRecognitionLevelAccurate = 0（准确优先）
            let _: () = msg_send![req, setRecognitionLevel: 0isize];
            let _: () = msg_send![req, setUsesLanguageCorrection: Bool::YES];
            if !langs.is_empty() {
                let arr: *mut AnyObject = msg_send![class!(NSMutableArray), array];
                for l in langs {
                    let _: () = msg_send![arr, addObject: ns_string(l)];
                }
                let _: () = msg_send![req, setRecognitionLanguages: arr];
            }
            let reqs: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: req];
            let mut err: *mut AnyObject = null_mut();
            let err_ptr: *mut *mut AnyObject = &mut err;
            let ok: Bool = msg_send![handler, performRequests: reqs, error: err_ptr];
            let result = if ok.as_bool() {
                Ok(collect(req, w, h))
            } else {
                let msg = if err.is_null() {
                    None
                } else {
                    let d: *mut AnyObject = msg_send![err, localizedDescription];
                    to_string(d)
                };
                Err(format!("识别失败：{}", msg.unwrap_or_else(|| "未知错误".into())))
            };
            let _: () = msg_send![req, release];
            let _: () = msg_send![handler, release];
            result
        })
    }

    unsafe fn collect(req: *mut AnyObject, w: f32, h: f32) -> Vec<Frag> {
        let mut out = Vec::new();
        let results: *mut AnyObject = msg_send![req, results];
        if results.is_null() {
            return out;
        }
        let n: usize = msg_send![results, count];
        for i in 0..n {
            let obs: *mut AnyObject = msg_send![results, objectAtIndex: i];
            if obs.is_null() {
                continue;
            }
            let cands: *mut AnyObject = msg_send![obs, topCandidates: 1usize];
            if cands.is_null() {
                continue;
            }
            let m: usize = msg_send![cands, count];
            if m == 0 {
                continue;
            }
            let best: *mut AnyObject = msg_send![cands, objectAtIndex: 0usize];
            if best.is_null() {
                continue;
            }
            let s: *mut AnyObject = msg_send![best, string];
            let Some(text) = to_string(s) else { continue };
            let text = text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            // boundingBox 是 0~1 的比例，原点在左下角
            let bb: CGRect = msg_send![obs, boundingBox];
            out.push(Frag {
                text,
                x0: bb.origin.x as f32 * w,
                x1: (bb.origin.x + bb.size.width) as f32 * w,
                top: (1.0 - bb.origin.y - bb.size.height) as f32 * h,
                bottom: (1.0 - bb.origin.y) as f32 * h,
            });
        }
        out
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::Frag;
    use std::path::Path;

    pub fn screen_capture_allowed() -> bool {
        false
    }

    pub fn recognize(_path: &Path, _langs: &[String], _w: f32, _h: f32) -> Result<Vec<Frag>, String> {
        Err("文字识别只支持 macOS".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frag(text: &str, x0: f32, x1: f32, top: f32, bottom: f32) -> Frag {
        Frag {
            text: text.into(),
            x0,
            x1,
            top,
            bottom,
        }
    }

    #[test]
    fn rows_and_paragraphs() {
        let lines = assemble(vec![
            // 故意打乱顺序
            frag("第二行", 10.0, 100.0, 40.0, 60.0),
            frag("标题", 10.0, 60.0, 10.0, 30.0),
            frag("右边", 62.0, 100.0, 12.0, 31.0),
            frag("Hello", 10.0, 60.0, 130.0, 150.0),
            frag("world", 66.0, 120.0, 131.0, 150.0),
            frag("右栏", 300.0, 340.0, 41.0, 60.0),
        ]);
        assert_eq!(lines, vec!["标题右边", "第二行    右栏", "", "Hello world"]);
        assert!(assemble(Vec::new()).is_empty());
    }

    #[test]
    fn merging() {
        let lines: Vec<String> = ["这是一段被截图", "折成两行的中文。", "", "An inter-", "national test", "of OCR."]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(merge_paragraphs(&lines), "这是一段被截图折成两行的中文。\nAn international test of OCR.");
    }

    #[test]
    fn image_types() {
        assert!(is_image_path(Path::new("/a/b.PNG")));
        assert!(is_image_path(Path::new("x.heic")));
        assert!(!is_image_path(Path::new("x.pdf")));
    }

    /// 实际调用 Vision：白色图片里没有文字，应该成功返回空结果
    #[test]
    #[cfg(target_os = "macos")]
    fn vision_runs_on_blank_image() {
        let p = std::env::temp_dir().join(format!("raycn-ocr-test-{}.png", std::process::id()));
        let rgba = vec![255u8; 64 * 48 * 4];
        image::save_buffer_with_format(&p, &rgba, 64, 48, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).unwrap();
        let r = recognize_file(&p, &default_languages()).expect("Vision 应该能正常运行");
        assert!(r.text.is_empty());
        let _ = fs::remove_file(&p);
    }
}
