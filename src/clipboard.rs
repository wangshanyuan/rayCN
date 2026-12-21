//! 剪贴板历史：后台每 0.5 秒检查一次剪贴板变化（NSPasteboard changeCount），
//! 记录文本、图片（保存为 PNG）和文件（只记录路径），
//! 保存到 ~/Library/Application Support/raycast-cn/clipboard.json 和 clipboard_images/。
//! 密码管理器标记为「隐藏 / 临时」的内容不会被记录。

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::data_dir;
use crate::platform;

/// 单条文本超过这个字节数就不记录
const MAX_TEXT_BYTES: usize = 200_000;
/// 图片超过这个像素数就不记录（约 8K × 5K）
const MAX_IMAGE_PIXELS: usize = 40_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind {
    #[default]
    Text,
    Image,
    Files,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipEntry {
    /// 文本内容；文件 = 路径（每行一个，用于搜索）；图片 = 空
    #[serde(default)]
    pub text: String,
    /// Unix 时间戳（秒）
    pub time: u64,
    #[serde(default)]
    pub kind: ClipKind,
    /// 图片文件名（在 clipboard_images 目录里）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub width: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: u32,
}

impl ClipEntry {
    fn text(text: String) -> Self {
        Self {
            text,
            time: now(),
            kind: ClipKind::Text,
            image: String::new(),
            files: Vec::new(),
            width: 0,
            height: 0,
        }
    }

    pub fn image_path(&self) -> Option<PathBuf> {
        (!self.image.is_empty()).then(|| images_dir().join(&self.image))
    }

    /// 列表里显示的标题
    pub fn title(&self) -> String {
        match self.kind {
            ClipKind::Text => one_line(&self.text),
            ClipKind::Image => format!("图片 {}×{}", self.width, self.height),
            ClipKind::Files => {
                let names: Vec<String> = self
                    .files
                    .iter()
                    .map(|f| {
                        std::path::Path::new(f)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| f.clone())
                    })
                    .collect();
                match names.len() {
                    0 => "（空）".into(),
                    1 => names[0].clone(),
                    n => format!("{} 个文件：{}", n, names.iter().take(4).cloned().collect::<Vec<_>>().join("、")),
                }
            }
        }
    }

    /// 用于搜索的文本
    pub fn search_text(&self) -> String {
        match self.kind {
            ClipKind::Text => self.text.clone(),
            ClipKind::Image => format!("图片 image {}x{}", self.width, self.height),
            ClipKind::Files => format!("文件 file {}", self.files.join("\n")),
        }
    }

    fn same_content(&self, other: &ClipEntry) -> bool {
        self.kind == other.kind && self.text == other.text && self.image == other.image && self.files == other.files
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ClipOptions {
    pub max: usize,
    pub images: bool,
    pub files: bool,
}

#[derive(Clone)]
pub struct ClipHistory {
    entries: Arc<Mutex<Vec<ClipEntry>>>,
    opts: ClipOptions,
    stop: Arc<AtomicBool>,
}

fn path() -> PathBuf {
    data_dir().join("clipboard.json")
}

pub fn images_dir() -> PathBuf {
    data_dir().join("clipboard_images")
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn save(list: &[ClipEntry]) {
    let _ = fs::create_dir_all(data_dir());
    if let Ok(text) = serde_json::to_string(list) {
        let _ = fs::write(path(), text);
    }
}

/// 删除不再被任何记录引用的图片
fn remove_orphans(removed: &[ClipEntry], kept: &[ClipEntry]) {
    let used: HashSet<&str> = kept.iter().map(|e| e.image.as_str()).collect();
    for e in removed {
        if !e.image.is_empty() && !used.contains(e.image.as_str()) {
            let _ = fs::remove_file(images_dir().join(&e.image));
        }
    }
}

impl ClipHistory {
    /// 读取历史并启动后台监听线程
    pub fn start(opts: ClipOptions) -> Self {
        let mut entries: Vec<ClipEntry> = fs::read_to_string(path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // 图片文件被删掉的记录直接丢弃
        entries.retain(|e| e.kind != ClipKind::Image || e.image_path().is_some_and(|p| p.exists()));
        let history = Self {
            entries: Arc::new(Mutex::new(entries)),
            opts: ClipOptions {
                max: opts.max.max(1),
                ..opts
            },
            stop: Arc::new(AtomicBool::new(false)),
        };
        let watcher = history.clone();
        std::thread::spawn(move || watcher.watch());
        history
    }

    fn watch(self) {
        let mut last_count: Option<isize> = None;
        while !self.stop.load(Ordering::SeqCst) {
            let (count, secret) = platform::pasteboard_state();
            if last_count != Some(count) {
                // 第一次只记下计数，不记录 RayCN 启动前就在剪贴板里的内容
                let first = last_count.is_none();
                last_count = Some(count);
                if !secret && !first {
                    self.capture();
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// 读取剪贴板：文件 > 文本 > 图片（复制富文本时通常也带一张预览图，所以文本优先）
    fn capture(&self) {
        if self.opts.files {
            let files = platform::pasteboard_files();
            if !files.is_empty() {
                let files: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
                let mut e = ClipEntry::text(files.join("\n"));
                e.kind = ClipKind::Files;
                e.files = files;
                self.push(e);
                return;
            }
        }
        if let Some(text) = platform::read_text() {
            if !text.trim().is_empty() {
                if text.len() <= MAX_TEXT_BYTES {
                    self.push(ClipEntry::text(text));
                }
                return;
            }
        }
        if self.opts.images {
            if let Some((w, h, rgba)) = platform::read_image() {
                if let Some(e) = save_image(w, h, &rgba) {
                    self.push(e);
                }
            }
        }
    }

    fn push(&self, entry: ClipEntry) {
        let Ok(mut list) = self.entries.lock() else { return };
        if list.first().is_some_and(|e| e.same_content(&entry)) {
            return;
        }
        // 已存在的相同内容移到最前
        list.retain(|e| !e.same_content(&entry));
        list.insert(0, entry);
        if list.len() > self.opts.max {
            let removed = list.split_off(self.opts.max);
            remove_orphans(&removed, &list);
        }
        save(&list);
    }

    /// 停止后台监听（关闭剪贴板历史、修改设置时）
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn snapshot(&self) -> Vec<ClipEntry> {
        self.entries.lock().map(|l| l.clone()).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut list) = self.entries.lock() {
            let removed = std::mem::take(&mut *list);
            remove_orphans(&removed, &[]);
            save(&list);
        }
    }

    /// 删除一条记录
    pub fn remove(&self, entry: &ClipEntry) {
        if let Ok(mut list) = self.entries.lock() {
            let (removed, kept): (Vec<ClipEntry>, Vec<ClipEntry>) = list.drain(..).partition(|e| e.same_content(entry));
            *list = kept;
            remove_orphans(&removed, &list);
            save(&list);
        }
    }
}

/// 保存剪贴板图片为 PNG（文件名 = 内容哈希，相同的图片只存一份）
fn save_image(width: usize, height: usize, rgba: &[u8]) -> Option<ClipEntry> {
    if width == 0 || height == 0 || width * height > MAX_IMAGE_PIXELS || rgba.len() < width * height * 4 {
        return None;
    }
    let mut h = DefaultHasher::new();
    (width, height).hash(&mut h);
    rgba.hash(&mut h);
    let name = format!("{:016x}.png", h.finish());
    let dir = images_dir();
    let file = dir.join(&name);
    if !file.exists() {
        fs::create_dir_all(&dir).ok()?;
        let img = image::RgbaImage::from_raw(width as u32, height as u32, rgba[..width * height * 4].to_vec())?;
        img.save_with_format(&file, image::ImageFormat::Png).ok()?;
    }
    let mut e = ClipEntry::text(String::new());
    e.kind = ClipKind::Image;
    e.image = name;
    e.width = width as u32;
    e.height = height as u32;
    Some(e)
}

/// 把一条记录写回剪贴板（用于粘贴 / 复制）
pub fn write_entry(e: &ClipEntry) -> Result<(), String> {
    match e.kind {
        ClipKind::Text => {
            if platform::copy_text(&e.text) {
                Ok(())
            } else {
                Err("复制到剪贴板失败".into())
            }
        }
        ClipKind::Image => {
            let p = e.image_path().ok_or("图片文件不存在")?;
            let img = image::open(&p).map_err(|err| format!("无法读取图片：{err}"))?.to_rgba8();
            let (w, h) = (img.width() as usize, img.height() as usize);
            platform::write_image(w, h, img.into_raw()).map_err(|err| format!("复制图片失败：{err}"))
        }
        ClipKind::Files => {
            let paths: Vec<PathBuf> = e.files.iter().map(PathBuf::from).filter(|p| p.exists()).collect();
            if paths.is_empty() {
                return Err("这些文件已经不存在了".into());
            }
            if platform::set_clipboard_files(&paths) {
                Ok(())
            } else {
                Err("复制文件失败".into())
            }
        }
    }
}

/// "3 分钟前" 这种相对时间
pub fn ago(now: u64, t: u64) -> String {
    let d = now.saturating_sub(t);
    match d {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", d / 60),
        3600..=86399 => format!("{} 小时前", d / 3600),
        _ => format!("{} 天前", d / 86400),
    }
}

/// 多行文本压成一行用于显示
pub fn one_line(text: &str) -> String {
    let head: String = text.chars().take(300).collect();
    head.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_format_still_loads() {
        let v: Vec<ClipEntry> = serde_json::from_str(r#"[{"text":"hi","time":1}]"#).unwrap();
        assert_eq!(v[0].kind, ClipKind::Text);
        assert_eq!(v[0].title(), "hi");
    }

    #[test]
    fn titles() {
        let mut e = ClipEntry::text(String::new());
        e.kind = ClipKind::Files;
        e.files = vec!["/a/报告.pdf".into(), "/a/b.png".into()];
        assert_eq!(e.title(), "2 个文件：报告.pdf、b.png");
        e.kind = ClipKind::Image;
        e.width = 10;
        e.height = 20;
        assert_eq!(e.title(), "图片 10×20");
    }
}
