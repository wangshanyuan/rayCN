//! 应用图标：从 .app 中提取图标，转成 64px PNG 缓存到 ~/Library/Caches/raycast-cn/icons
//!
//! 1. 优先用 Info.plist 指定的 .icns，交给系统自带的 `sips` 转换（快）
//! 2. 只有 Assets.car 的应用（新版系统应用常见）用系统接口 NSWorkspace 取访达里的图标
//! 3. 都失败时显示文字徽标
//!
//! 文件缩略图用 QuickLook 的系统接口生成（见 thumbs.rs），不再启动 qlmanage 进程
//! （打包成 .app 后每个 qlmanage 都会在程序坞里出现一个退不掉的图标）

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use eframe::egui;

const ICON_PX: u32 = 64;
const WORKERS: usize = 4;
/// 生成文件缩略图的后台线程数（所有请求排队，同一时间最多这么多个在生成）
const THUMB_WORKERS: usize = 2;

type Loaded = (PathBuf, egui::ColorImage);

pub struct IconStore {
    textures: HashMap<PathBuf, egui::TextureHandle>,
    /// 已经开始加载的路径（避免重复加载）
    requested: HashSet<PathBuf>,
    tx: mpsc::Sender<Loaded>,
    rx: mpsc::Receiver<Loaded>,
}

impl IconStore {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            textures: HashMap::new(),
            requested: HashSet::new(),
            tx,
            rx,
        }
    }

    /// 在后台线程中加载一批应用图标（已加载的跳过）
    pub fn load(&mut self, apps: Vec<PathBuf>, ctx: &egui::Context) {
        let todo: Vec<PathBuf> = apps
            .into_iter()
            .filter(|p| !self.textures.contains_key(p) && self.requested.insert(p.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        let chunk = todo.len().div_ceil(WORKERS).max(1);
        for part in todo.chunks(chunk) {
            let part = part.to_vec();
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                for app in part {
                    if let Some(img) = load_icon(&app) {
                        if tx.send((app, img)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                }
            });
        }
    }

    /// 加载彩色 Emoji 图片（key 用 emoji_key 生成）
    pub fn load_emojis(&mut self, list: Vec<String>, ctx: &egui::Context) {
        let todo: Vec<String> = list
            .into_iter()
            .filter(|e| {
                let k = emoji_key(e);
                !self.textures.contains_key(&k) && self.requested.insert(k)
            })
            .collect();
        if todo.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for e in todo {
                let Some((w, h, rgba)) = crate::platform::render_emoji(&e, 64.0) else { continue };
                let img = egui::ColorImage::from_rgba_premultiplied([w, h], &rgba);
                if tx.send((emoji_key(&e), img)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }

    /// 加载图片缩略图（剪贴板里的图片）
    pub fn load_images(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let todo: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !self.textures.contains_key(p) && self.requested.insert(p.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for p in todo {
                let Ok(img) = image::open(&p) else { continue };
                let t = img.thumbnail(96, 96).to_rgba8();
                let size = [t.width() as usize, t.height() as usize];
                let ci = egui::ColorImage::from_rgba_unmultiplied(size, t.as_raw());
                if tx.send((p, ci)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }

    /// 加载文件缩略图（访达里看到的那种：PDF 第一页、图片、视频画面等），生成后缓存。
    /// 所有请求放进同一个队列，由固定的几个后台线程处理，不会一下子开很多线程
    pub fn load_thumbs(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let todo: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !self.textures.contains_key(p) && self.requested.insert(p.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        let queue = thumb_queue();
        for p in todo {
            let _ = queue.send(ThumbJob {
                path: p,
                tx: self.tx.clone(),
                ctx: ctx.clone(),
            });
        }
    }

    /// 在主线程把解码好的图片上传为纹理
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((path, img)) = self.rx.try_recv() {
            let name = format!("icon:{}", path.display());
            let tex = ctx.load_texture(name, img, egui::TextureOptions::LINEAR);
            self.textures.insert(path, tex);
        }
    }

    pub fn get(&self, p: &Path) -> Option<&egui::TextureHandle> {
        self.textures.get(p)
    }
}

struct ThumbJob {
    path: PathBuf,
    tx: mpsc::Sender<Loaded>,
    ctx: egui::Context,
}

/// 缩略图队列：第一次用到时启动后台线程
fn thumb_queue() -> &'static mpsc::Sender<ThumbJob> {
    static QUEUE: OnceLock<mpsc::Sender<ThumbJob>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<ThumbJob>();
        let rx = Arc::new(Mutex::new(rx));
        for n in 0..THUMB_WORKERS {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("raycn-thumb-{n}")).spawn(move || loop {
                let job = match rx.lock() {
                    Ok(r) => match r.recv() {
                        Ok(j) => j,
                        Err(_) => break,
                    },
                    Err(_) => break,
                };
                if let Some(img) = load_thumb(&job.path) {
                    if job.tx.send((job.path, img)).is_ok() {
                        job.ctx.request_repaint();
                    }
                }
            });
        }
        tx
    })
}

/// 一个文件的缩略图：先看缓存；没有就生成（没有缩略图的文件用访达里的图标）
fn load_thumb(p: &Path) -> Option<egui::ColorImage> {
    if p.extension().and_then(|e| e.to_str()) == Some("app") {
        return load_icon(p);
    }
    let cached = cache_file(p);
    if cached.with_extension("none").exists() {
        return None;
    }
    if !cached.exists() {
        let _ = fs::create_dir_all(cache_dir());
        let img = crate::thumbs::thumbnail(p, ICON_PX).or_else(|| crate::thumbs::icon(p, ICON_PX));
        match img {
            Some(img) if crate::thumbs::save_png(&img, &cached) => {}
            _ => {
                let _ = fs::write(cached.with_extension("none"), b"");
                return None;
            }
        }
    }
    decode_png(&cached)
}

/// Emoji 图片在图标缓存里的 key（不是真实路径）
pub fn emoji_key(e: &str) -> PathBuf {
    PathBuf::from(format!("emoji://{e}"))
}

pub fn is_emoji_key(p: &Path) -> bool {
    p.to_string_lossy().starts_with("emoji://")
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("raycast-cn")
        .join("icons")
}

/// 缓存文件名 = 路径哈希 + 应用修改时间（应用更新后自动重新生成）
fn cache_file(app: &Path) -> PathBuf {
    let mut h = DefaultHasher::new();
    app.hash(&mut h);
    let mtime = fs::metadata(app)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    cache_dir().join(format!("{:016x}-{mtime}.png", h.finish()))
}

fn load_icon(app: &Path) -> Option<egui::ColorImage> {
    let cached = cache_file(app);
    let failed_marker = cached.with_extension("none");
    if failed_marker.exists() {
        return None;
    }

    if !cached.exists() {
        let _ = fs::create_dir_all(cache_dir());
        let ok = find_icns(app, false).is_some_and(|icns| sips_to_png(&icns, &cached))
            || native_icon_to_png(app, &cached)
            || find_icns(app, true).is_some_and(|icns| sips_to_png(&icns, &cached));
        if !ok {
            let _ = fs::write(&failed_marker, b"");
            return None;
        }
    }

    decode_png(&cached)
}

fn decode_png(path: &Path) -> Option<egui::ColorImage> {
    let bytes = fs::read(path).ok()?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// 查找应用图标文件；`any = true` 时退而求其次取 Resources 里任意一个 .icns
fn find_icns(app: &Path, any: bool) -> Option<PathBuf> {
    let res = app.join("Contents/Resources");

    if any {
        return fs::read_dir(&res)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("icns"));
    }

    let info = plist::Value::from_file(app.join("Contents/Info.plist")).ok();
    let dict = info.as_ref().and_then(|v| v.as_dictionary());
    for key in ["CFBundleIconFile", "CFBundleIconName"] {
        if let Some(name) = dict.and_then(|d| d.get(key)).and_then(|v| v.as_string()) {
            for candidate in [res.join(name), res.join(format!("{name}.icns"))] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let default = res.join("AppIcon.icns");
    default.is_file().then_some(default)
}

fn sips_to_png(icns: &Path, out: &Path) -> bool {
    let ok = Command::new("sips")
        .args(["-s", "format", "png", "-Z"])
        .arg(ICON_PX.to_string())
        .arg(icns)
        .arg("--out")
        .arg(out)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    ok && out.exists()
}

/// 用系统接口取访达里的图标（只有 Assets.car、没有 .icns 的应用也能取到）
fn native_icon_to_png(app: &Path, out: &Path) -> bool {
    crate::thumbs::icon(app, ICON_PX).is_some_and(|img| crate::thumbs::save_png(&img, out))
}
