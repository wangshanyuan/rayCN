//! 自建文件索引（不依赖 Spotlight）
//!
//! - 后台扫描个人文件夹（和设置里加的目录），记录文件名、修改时间、大小，按文件名搜索几毫秒就能出结果
//! - 中文文件名会同时记录拼音，`jl` / `jianli` 都能搜到「简历.pdf」
//! - 用 FSEvents（notify 库）实时监听文件变化，新建、删除、改名立即更新
//! - 索引缓存在 ~/Library/Caches/raycast-cn/file_index.tsv，下次启动立即可用，然后在后台重新扫描一遍补上离线期间的变化
//! - 跳过隐藏文件、~/Library、node_modules、target 等目录，以及设置里排除的目录；iCloud 云盘和 ~/Library/CloudStorage 下的云盘会单独加入
//! - 扫描线程使用后台 I/O 优先级，不影响前台应用
//! - 网络盘（SMB / NFS / AFP / WebDAV）：每个盘单独一个线程扫描，不拖慢本机文件的索引；/Volumes 下的网络盘挂上后自动加入，
//!   断开后隐藏它的结果（缓存保留，重新挂上马上能搜），并按设置的间隔定时重新扫描，补上别人改的文件
//! - 默认不进入索引目录里挂载的其他磁盘（例如挂在个人文件夹里的 ~/Kiri），可以在设置里打开

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::files::{is_bundle, is_noisy, FileHit};
use crate::matcher::pinyin_forms;
use crate::mounts;

/// 索引最多记录的条目数（防止扫描到超大目录时占用太多内存）
const MAX_ENTRIES: usize = 3_000_000;
const MAX_DEPTH: usize = 40;
/// 每次搜索最多收集的结果数
const MAX_COLLECT: usize = 20_000;
/// 定期重新扫描的间隔
const RESCAN_EVERY: Duration = Duration::from_secs(12 * 3600);
const CACHE_HEADER: &str = "#raycn-file-index v1";
/// 多久检查一次挂载变化（只读挂载表，不访问网络）
const MOUNT_POLL: Duration = Duration::from_secs(3);

/// 扫描时跳过的目录名
pub const SKIP_DIRS: &[&str] = &[
    "Library", "node_modules", "target", "Pods", "DerivedData", "__pycache__", "site-packages",
    "bower_components", "vendor", "Caches", "venv", "env", "build-cache",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindFilter {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Code,
    App,
}

impl KindFilter {
    fn parse(tag: &str) -> Option<Self> {
        Some(match tag.to_lowercase().as_str() {
            "文件夹" | "目录" | "folder" | "dir" => KindFilter::Folder,
            "图片" | "图" | "照片" | "image" | "img" | "photo" => KindFilter::Image,
            "视频" | "video" | "movie" => KindFilter::Video,
            "音频" | "音乐" | "audio" | "music" => KindFilter::Audio,
            "文档" | "doc" | "docs" | "document" => KindFilter::Document,
            "压缩包" | "压缩" | "archive" | "zip" => KindFilter::Archive,
            "代码" | "code" => KindFilter::Code,
            "应用" | "app" => KindFilter::App,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            KindFilter::Folder => "文件夹",
            KindFilter::Image => "图片",
            KindFilter::Video => "视频",
            KindFilter::Audio => "音频",
            KindFilter::Document => "文档",
            KindFilter::Archive => "压缩包",
            KindFilter::Code => "代码",
            KindFilter::App => "应用",
        }
    }

    fn exts(self) -> &'static [&'static str] {
        match self {
            KindFilter::Image => &["png", "jpg", "jpeg", "gif", "heic", "heif", "webp", "bmp", "tif", "tiff", "svg", "psd", "raw", "cr2", "nef", "arw", "dng", "ico"],
            KindFilter::Video => &["mp4", "mov", "m4v", "avi", "mkv", "flv", "wmv", "webm", "mpg", "mpeg", "3gp"],
            KindFilter::Audio => &["mp3", "m4a", "wav", "flac", "aac", "ogg", "aiff", "aif", "wma", "opus"],
            KindFilter::Document => &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "key", "pages", "numbers", "txt", "md", "rtf", "csv", "epub", "wps", "et", "dps", "ofd", "odt", "ods"],
            KindFilter::Archive => &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "dmg", "iso", "pkg"],
            KindFilter::Code => &["rs", "py", "js", "ts", "tsx", "jsx", "go", "java", "c", "cc", "cpp", "h", "hpp", "swift", "kt", "rb", "php", "sh", "zsh", "json", "yaml", "yml", "toml", "html", "css", "scss", "sql", "vue", "lua", "dart"],
            KindFilter::App => &["app"],
            KindFilter::Folder => &[],
        }
    }

    pub fn matches(self, name_lower: &str, is_dir: bool) -> bool {
        let ext = name_lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        match self {
            KindFilter::Folder => is_dir && !is_bundle(name_lower),
            KindFilter::App => ext == "app",
            k => !is_dir && k.exts().contains(&ext),
        }
    }
}

/// 解析后的文件搜索条件：关键词 + 扩展名（.pdf）+ 类型（#图片）
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub words: Vec<String>,
    pub exts: Vec<String>,
    pub kind: Option<KindFilter>,
}

impl Query {
    pub fn parse(q: &str) -> Self {
        let mut out = Query::default();
        for tok in q.split_whitespace() {
            let lower = tok.to_lowercase();
            if let Some(tag) = lower.strip_prefix('#').or_else(|| lower.strip_prefix('＃')) {
                if let Some(k) = KindFilter::parse(tag) {
                    out.kind = Some(k);
                    continue;
                }
            }
            if let Some(ext) = lower.strip_prefix('.') {
                if !ext.is_empty() && ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                    out.exts.push(ext.to_string());
                    continue;
                }
            }
            out.words.push(lower);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.exts.is_empty() && self.kind.is_none()
    }

    /// 扩展名 / 类型筛选
    pub fn accepts(&self, name_lower: &str, is_dir: bool) -> bool {
        if !self.exts.is_empty() {
            let ext = name_lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
            if !self.exts.iter().any(|e| e == ext) {
                return false;
            }
        }
        self.kind.map_or(true, |k| k.matches(name_lower, is_dir))
    }

    pub fn filter_label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(k) = self.kind {
            parts.push(k.label().to_string());
        }
        if !self.exts.is_empty() {
            parts.push(self.exts.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(" "));
        }
        parts.join(" ")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Meta {
    /// 小写文件名
    name: Box<str>,
    /// 中文文件名的全拼 / 首字母（不含中文时为空）
    py: Option<(Box<str>, Box<str>)>,
    mtime: u64,
    size: u64,
    is_dir: bool,
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c))
}

pub(crate) fn make_meta(name: &str, mtime: u64, size: u64, is_dir: bool) -> Meta {
    let lower = name.to_lowercase();
    let py = if has_cjk(name) {
        let (full, initials) = pinyin_forms(name);
        Some((full.into_boxed_str(), initials.into_boxed_str()))
    } else {
        None
    };
    Meta {
        name: lower.into_boxed_str(),
        py,
        mtime,
        size,
        is_dir,
    }
}

fn secs(t: std::io::Result<SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now() -> u64 {
    secs(Ok(SystemTime::now()))
}

/// 索引选项（设置 →「文件搜索」）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexOptions {
    /// 进入索引目录里挂载的其他磁盘（例如挂在个人文件夹里的网络盘）
    pub cross_mounts: bool,
    /// /Volumes 下的网络盘挂上后自动加入索引
    pub auto_network: bool,
    /// 网络盘每隔多少分钟重新扫描一次，0 = 只在挂上时扫描
    pub network_rescan_mins: u64,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            cross_mounts: false,
            auto_network: true,
            network_rescan_mins: 30,
        }
    }
}

#[derive(Clone, Debug)]
struct IndexCfg {
    /// 设置里的目录（加上 iCloud 云盘等），决定缓存是否还能用
    base_roots: Vec<PathBuf>,
    /// 实际扫描的根目录 = base_roots + 自动加入的网络盘 / 挂载点（挂载变化时更新）
    roots: Vec<PathBuf>,
    /// 排除的目录名（不含 /）
    exclude_names: Vec<String>,
    /// 排除的路径（含 /）
    exclude_paths: Vec<String>,
    /// 现在所有的挂载点（不含 /）：扫描时不进入别的盘
    mount_points: Vec<String>,
    opts: IndexOptions,
}

impl IndexCfg {
    #[cfg(test)]
    fn simple(roots: Vec<PathBuf>, exclude_names: Vec<String>, exclude_paths: Vec<String>) -> Self {
        Self {
            base_roots: roots.clone(),
            roots,
            exclude_names,
            exclude_paths,
            mount_points: Vec::new(),
            opts: IndexOptions::default(),
        }
    }

    fn signature(&self) -> String {
        let mut parts: Vec<String> = self.base_roots.iter().map(|p| p.display().to_string()).collect();
        parts.extend(self.exclude_names.iter().map(|n| format!("-{n}")));
        parts.extend(self.exclude_paths.iter().map(|n| format!("-{n}")));
        parts.push(format!("cross={} auto={}", self.opts.cross_mounts, self.opts.auto_network));
        parts.join("\u{1f}")
    }

    /// 设置里排除了这个目录（目录名或路径）
    fn excludes(&self, path: &Path) -> bool {
        let s = path.to_string_lossy();
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.exclude_names.iter().any(|n| *n == name) || self.exclude_paths.iter().any(|p| s.starts_with(p.as_str()))
    }

    fn skip_dir_name(&self, name: &str) -> bool {
        name.starts_with('.') || SKIP_DIRS.contains(&name) || self.exclude_names.iter().any(|n| n == name)
    }

    /// 文件变化事件里的路径是否在索引范围内
    fn in_scope(&self, path: &Path) -> bool {
        // 取最具体的根目录（例如 iCloud 云盘在个人文件夹下面，但它自己是一个根目录）
        let Some(root) = self.roots.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len()) else {
            return false;
        };
        if !self.exclude_paths.is_empty() {
            let s = path.to_string_lossy();
            if self.exclude_paths.iter().any(|p| s.starts_with(p.as_str())) {
                return false;
            }
        }
        // 在别的盘上（挂载点比根目录更深，而且不是根目录自己）
        if !self.mount_points.is_empty() {
            let s = path.to_string_lossy();
            let root_len = root.as_os_str().len();
            if self.mount_points.iter().any(|m| m.len() > root_len && under(&s, m)) {
                return false;
            }
        }
        let Ok(rel) = path.strip_prefix(root) else { return false };
        let mut it = rel.components().peekable();
        while let Some(c) = it.next() {
            let name = c.as_os_str().to_string_lossy();
            if name.starts_with('.') {
                return false;
            }
            // 中间的目录：跳过的目录名、应用包等内部
            if it.peek().is_some() && (self.skip_dir_name(&name) || is_bundle(&name)) {
                return false;
            }
        }
        true
    }
}

/// path 就是 dir，或者在 dir 里面
fn under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || dir.ends_with('/'))
}

/// 一个网络盘根目录的状态（设置窗口里显示）
#[derive(Clone, Debug)]
pub struct NetRoot {
    pub path: PathBuf,
    /// SMB / NFS / AFP / WebDAV
    pub kind: String,
    pub online: bool,
    pub scanning: bool,
    /// 上次扫描完成的时间（秒），0 = 这次运行还没扫描过
    pub last_scan: u64,
    /// 自动加入的（不是设置里写的目录）
    pub auto: bool,
}

#[derive(Default)]
struct NetState {
    /// 已经读过挂载表
    known: bool,
    /// 挂着的 /Volumes/xxx
    volumes: HashSet<String>,
    /// 断开的网络盘（"路径/"）：它们的结果先隐藏
    offline: Vec<String>,
    roots: Vec<NetRoot>,
    /// 上次的挂载表 + 配置，用来判断有没有变化
    sig: String,
}

impl NetState {
    fn hidden(&self, path: &str) -> bool {
        if self.known {
            if let Some(rest) = path.strip_prefix("/Volumes/") {
                let name = rest.split('/').next().unwrap_or("");
                if !self.volumes.contains(name) {
                    return true;
                }
            }
        }
        self.offline.iter().any(|o| path.starts_with(o.as_str()))
    }

}

fn dir_prefix(p: &Path) -> String {
    let s = p.to_string_lossy();
    if s.ends_with('/') {
        s.to_string()
    } else {
        format!("{s}/")
    }
}

#[derive(Default)]
struct State {
    loaded: bool,
    building: bool,
    scanned: usize,
    built_at: u64,
    count: usize,
    error: Option<String>,
}

struct Inner {
    map: RwLock<HashMap<Box<str>, Meta>>,
    state: Mutex<State>,
    cfg: Mutex<Option<IndexCfg>>,
    /// 扫描期间收到的文件变化，扫描结束后重新应用
    pending: Mutex<Vec<PathBuf>>,
    building: AtomicBool,
    /// 每次重新配置 / 重建都会增加，旧的扫描线程看到后自动退出
    gen: AtomicU64,
    version: AtomicU64,
    scanned: AtomicUsize,
    ctx: Mutex<Option<egui::Context>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    /// 已经在监听的目录
    watched: Mutex<Vec<PathBuf>>,
    net: RwLock<NetState>,
    /// 同一时间只有一个线程处理挂载变化
    mount_lock: Mutex<()>,
    monitor_started: AtomicBool,
}

pub struct FileIndex {
    inner: Arc<Inner>,
}

/// 设置窗口、底栏显示的索引状态
pub struct IndexStatus {
    pub enabled: bool,
    pub ready: bool,
    pub building: bool,
    pub count: usize,
    pub scanned: usize,
    pub built_at: u64,
    pub error: Option<String>,
    pub network: Vec<NetRoot>,
}

impl IndexStatus {
    /// 设置窗口里每个网络盘一行
    pub fn network_lines(&self) -> Vec<String> {
        self.network
            .iter()
            .map(|n| {
                let state = if !n.online {
                    "已断开，结果先隐藏".to_string()
                } else if n.scanning {
                    "正在扫描…".to_string()
                } else if n.last_scan > 0 {
                    format!("已连接 · {}扫描", ago(n.last_scan))
                } else {
                    "已连接 · 等待扫描".to_string()
                };
                let auto = if n.auto { "（自动加入）" } else { "" };
                format!("{} {}{auto} · {state}", n.kind, n.path.display())
            })
            .collect()
    }

    pub fn text(&self) -> String {
        if !self.enabled {
            return "文件索引已关闭（只用 Spotlight）".into();
        }
        let count = wan(self.count);
        let mut s = if !self.ready {
            format!("正在建立文件索引… 已扫描 {}", wan(self.scanned))
        } else if self.building {
            format!("已索引 {count} 个文件 · 正在后台更新（已扫描 {}）", wan(self.scanned))
        } else if self.built_at > 0 {
            format!("已索引 {count} 个文件 · {}更新", ago(self.built_at))
        } else {
            format!("已索引 {count} 个文件")
        };
        if !self.network.is_empty() {
            let off = self.network.iter().filter(|n| !n.online).count();
            let busy = self.network.iter().filter(|n| n.scanning).count();
            s.push_str(&format!(" · 网络盘 {} 个", self.network.len()));
            if off > 0 {
                s.push_str(&format!("（{off} 个已断开）"));
            }
            if busy > 0 {
                s.push_str(&format!(" · 正在扫描 {busy} 个网络盘"));
            }
        }
        if let Some(e) = &self.error {
            s.push_str(&format!(" · {e}"));
        }
        s
    }
}

fn wan(n: usize) -> String {
    if n >= 10_000 {
        format!("{:.1} 万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

fn ago(t: u64) -> String {
    let d = now().saturating_sub(t);
    match d {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", d / 60),
        3600..=86399 => format!("{} 小时前", d / 3600),
        _ => format!("{} 天前", d / 86400),
    }
}

fn cache_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("raycast-cn")
        .join("file_index.tsv")
}

/// 把当前线程设为后台优先级（降低 CPU 和磁盘 I/O 优先级）
fn lower_priority() {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn setpriority(which: i32, who: u32, prio: i32) -> i32;
        }
        const PRIO_DARWIN_THREAD: i32 = 3;
        const PRIO_DARWIN_BG: i32 = 0x1000;
        unsafe {
            setpriority(PRIO_DARWIN_THREAD, 0, PRIO_DARWIN_BG);
        }
    }
}

impl FileIndex {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(Inner {
                map: RwLock::new(HashMap::new()),
                state: Mutex::new(State::default()),
                cfg: Mutex::new(None),
                pending: Mutex::new(Vec::new()),
                building: AtomicBool::new(false),
                gen: AtomicU64::new(0),
                version: AtomicU64::new(0),
                scanned: AtomicUsize::new(0),
                ctx: Mutex::new(None),
                watcher: Mutex::new(None),
                watched: Mutex::new(Vec::new()),
                net: RwLock::new(NetState::default()),
                mount_lock: Mutex::new(()),
                monitor_started: AtomicBool::new(false),
            }),
        })
    }

    /// 索引有变化（加载完成、扫描完成）时增加
    pub fn version(&self) -> u64 {
        self.inner.version.load(Ordering::SeqCst)
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.cfg.lock().map(|c| c.is_some()).unwrap_or(false)
    }

    /// 索引可以用来搜索（已经从缓存加载或者扫描过一次）
    pub fn is_ready(&self) -> bool {
        self.is_enabled() && self.inner.state.lock().map(|s| s.loaded).unwrap_or(false)
    }

    pub fn status(&self) -> IndexStatus {
        let enabled = self.is_enabled();
        let count = self.inner.map.read().map(|m| m.len()).unwrap_or(0);
        let network = if enabled { self.inner.net.read().map(|n| n.roots.clone()).unwrap_or_default() } else { Vec::new() };
        let s = self.inner.state.lock();
        match s {
            Ok(s) => IndexStatus {
                enabled,
                ready: s.loaded,
                building: s.building,
                count,
                scanned: self.inner.scanned.load(Ordering::Relaxed).max(s.scanned),
                built_at: s.built_at,
                error: s.error.clone(),
                network,
            },
            Err(_) => IndexStatus {
                enabled,
                ready: false,
                building: false,
                count,
                scanned: 0,
                built_at: 0,
                error: None,
                network,
            },
        }
    }

    /// 启用索引（或修改了扫描目录 / 排除目录 / 选项）。`exclude` 里含 / 的是路径，否则是目录名。
    /// 在主线程调用：这里不对目录做 stat（断线的网络盘上 stat 可能卡很久），检查都放到后台线程
    pub fn start(self: &Arc<Self>, roots: Vec<PathBuf>, exclude: &[String], opts: IndexOptions, ctx: &egui::Context) {
        let home = dirs::home_dir();
        let mut roots: Vec<PathBuf> = roots;
        // iCloud 云盘、第三方云盘在 ~/Library 下，扫描个人文件夹时会被跳过，单独加入
        if let Some(h) = &home {
            if roots.iter().any(|r| r == h) {
                for extra in [h.join("Library/Mobile Documents/com~apple~CloudDocs"), h.join("Library/CloudStorage")] {
                    if extra.is_dir() && !roots.contains(&extra) {
                        roots.push(extra);
                    }
                }
            }
        }
        // 去掉已经被其他根目录覆盖的目录（在 ~/Library 等会被跳过的目录下面的不算覆盖）
        let all = roots.clone();
        roots.retain(|r| !all.iter().any(|o| covered(r.as_path(), o.as_path())));
        roots.dedup();

        let mut exclude_names = Vec::new();
        let mut exclude_paths = Vec::new();
        for e in exclude {
            let e = e.trim().trim_end_matches('/');
            if e.is_empty() {
                continue;
            }
            if e.contains('/') {
                let p = match (e.strip_prefix("~/"), &home) {
                    (Some(rest), Some(h)) => h.join(rest).display().to_string(),
                    _ => e.to_string(),
                };
                exclude_paths.push(p);
            } else {
                exclude_names.push(e.to_string());
            }
        }
        let cfg = IndexCfg {
            base_roots: roots.clone(),
            roots,
            exclude_names,
            exclude_paths,
            mount_points: Vec::new(),
            opts,
        };

        if let Ok(mut c) = self.inner.ctx.lock() {
            *c = Some(ctx.clone());
        }
        // 配置没变：什么都不用做；只改了网络盘扫描间隔：更新一下就行
        if let Ok(mut cur) = self.inner.cfg.lock() {
            if let Some(c) = cur.as_mut() {
                if c.signature() == cfg.signature() {
                    c.opts.network_rescan_mins = cfg.opts.network_rescan_mins;
                    return;
                }
            }
        }
        if let Ok(mut c) = self.inner.cfg.lock() {
            *c = Some(cfg.clone());
        }
        let gen = self.inner.gen.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut n) = self.inner.net.write() {
            // 配置变了：网络盘也要按新的设置重新扫描
            n.sig.clear();
            for r in n.roots.iter_mut() {
                r.last_scan = 0;
            }
        }
        start_monitor(&self.inner);

        // 先加载缓存（马上可用），再读挂载表、开始监听，最后在后台重新扫描
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            lower_priority();
            if load_cache(&inner, &cfg, gen) {
                bump(&inner);
            }
            refresh_mounts(&inner, true);
            build(&inner, gen);
            // 定期重新扫描本机文件（网络盘由挂载监视线程按设置的间隔扫描）
            loop {
                std::thread::sleep(Duration::from_secs(600));
                if inner.gen.load(Ordering::SeqCst) != gen {
                    return;
                }
                let due = inner
                    .state
                    .lock()
                    .map(|s| now().saturating_sub(s.built_at) >= RESCAN_EVERY.as_secs())
                    .unwrap_or(false);
                if due {
                    build(&inner, gen);
                }
            }
        });
    }

    /// 关闭索引，释放内存
    pub fn stop(&self) {
        self.inner.gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut w) = self.inner.watcher.lock() {
            *w = None;
        }
        if let Ok(mut w) = self.inner.watched.lock() {
            w.clear();
        }
        if let Ok(mut n) = self.inner.net.write() {
            *n = NetState::default();
        }
        if let Ok(mut c) = self.inner.cfg.lock() {
            *c = None;
        }
        if let Ok(mut m) = self.inner.map.write() {
            *m = HashMap::new();
        }
        if let Ok(mut s) = self.inner.state.lock() {
            *s = State::default();
        }
        bump(&self.inner);
    }

    /// 立即重新扫描（本机文件 + 所有连着的网络盘）
    pub fn rebuild(&self) {
        if self.inner.cfg.lock().map(|c| c.is_none()).unwrap_or(true) {
            return;
        }
        let gen = self.inner.gen.load(Ordering::SeqCst);
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            lower_priority();
            refresh_mounts(&inner, true);
            let online: Vec<PathBuf> = inner
                .net
                .read()
                .map(|n| n.roots.iter().filter(|r| r.online).map(|r| r.path.clone()).collect())
                .unwrap_or_default();
            for r in online {
                scan_net(&inner, r, gen);
            }
            build(&inner, gen);
        });
    }

    /// 按文件名搜索。返回 (结果, 是否因为太多被截断)
    pub fn search(&self, q: &Query) -> (Vec<FileHit>, bool) {
        let mut hits = Vec::new();
        if q.is_empty() {
            return (hits, false);
        }
        let Ok(map) = self.inner.map.read() else { return (hits, false) };
        let Ok(net) = self.inner.net.read() else { return (hits, false) };
        let joined = q.words.join(" ");
        let mut truncated = false;
        for (path, m) in map.iter() {
            if !q.accepts(&m.name, m.is_dir) {
                continue;
            }
            let Some(tier) = match_tier(&q.words, &joined, path, m) else { continue };
            // 断开的网络盘、拔掉的硬盘：结果先隐藏
            if net.hidden(path) {
                continue;
            }
            hits.push(FileHit {
                path: PathBuf::from(&**path),
                mtime: m.mtime,
                size: m.size,
                is_dir: m.is_dir,
                tier,
            });
            if hits.len() >= MAX_COLLECT {
                truncated = true;
                break;
            }
        }
        (hits, truncated)
    }
}

/// 匹配等级（越小越相关）：0 完全相同，1 前缀，2 包含，3 拼音，4 关键词分布在文件名和所在文件夹里；None = 不匹配
pub(crate) fn match_tier(words: &[String], joined: &str, path: &str, m: &Meta) -> Option<u8> {
    if words.is_empty() {
        return Some(2);
    }
    let name = m.name.as_ref();
    let by_name = |w: &str| name.contains(w);
    let by_pinyin = |w: &str| {
        w.len() >= 2
            && w.bytes().all(|b| b.is_ascii_alphanumeric())
            && m.py.as_ref().is_some_and(|(full, init)| full.contains(w) || init.contains(w))
    };
    if words.iter().all(|w| by_name(w.as_str())) {
        let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
        return Some(if name == joined || stem == joined {
            0
        } else if name.starts_with(words[0].as_str()) {
            1
        } else {
            2
        });
    }
    if words.iter().all(|w| by_name(w.as_str()) || by_pinyin(w.as_str())) {
        return Some(3);
    }
    // 多个关键词：至少一个在文件名里，其余的可以在所在文件夹的路径里（例如 f 项目 报告）
    if words.len() >= 2 && words.iter().any(|w| by_name(w.as_str()) || by_pinyin(w.as_str())) {
        let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_lowercase();
        if words.iter().all(|w| by_name(w.as_str()) || by_pinyin(w.as_str()) || dir.contains(w.as_str())) {
            return Some(4);
        }
    }
    None
}

/// 索引数据变了（加载完成、扫描完成）：正在显示的搜索结果需要重新搜索
fn bump(inner: &Inner) {
    inner.version.fetch_add(1, Ordering::SeqCst);
    ping(inner);
}

/// 只是进度变了：刷新一下界面上的状态文字
fn ping(inner: &Inner) {
    if let Ok(c) = inner.ctx.lock() {
        if let Some(ctx) = c.as_ref() {
            ctx.request_repaint();
        }
    }
}

fn load_cache(inner: &Inner, cfg: &IndexCfg, gen: u64) -> bool {
    let Ok(f) = File::open(cache_path()) else { return false };
    let mut lines = BufReader::new(f).lines();
    let header = format!("{CACHE_HEADER}\t{}", cfg.signature());
    // 第一行：标识 + 配置签名 + 扫描时间
    let built_at: u64 = match lines.next() {
        Some(Ok(h)) => {
            let Some((sig, t)) = h.rsplit_once('\t') else { return false };
            if sig != header {
                return false;
            }
            t.parse().unwrap_or(0)
        }
        _ => return false,
    };
    let mut map: HashMap<Box<str>, Meta> = HashMap::new();
    for line in lines.map_while(Result::ok) {
        if inner.gen.load(Ordering::SeqCst) != gen {
            return false;
        }
        let mut parts = line.splitn(4, '\t');
        let (Some(mt), Some(sz), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        let meta = make_meta(name, mt.parse().unwrap_or(0), sz.parse().unwrap_or(0), d == "1");
        map.insert(path.into(), meta);
        if map.len() >= MAX_ENTRIES {
            break;
        }
    }
    if inner.gen.load(Ordering::SeqCst) != gen {
        return false;
    }
    let count = map.len();
    if let Ok(mut m) = inner.map.write() {
        // 如果监听线程在这期间已经写入了内容，合并进去
        for (k, v) in m.drain() {
            map.insert(k, v);
        }
        *m = map;
    }
    if let Ok(mut s) = inner.state.lock() {
        s.loaded = true;
        s.built_at = built_at;
        s.count = count;
    }
    true
}

fn save_cache(map: &HashMap<Box<str>, Meta>, cfg: &IndexCfg, built_at: u64) -> std::io::Result<()> {
    let path = cache_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut w = BufWriter::new(File::create(&tmp)?);
        writeln!(w, "{CACHE_HEADER}\t{}\t{built_at}", cfg.signature())?;
        for (p, m) in map {
            if p.contains('\n') || p.contains('\t') {
                continue;
            }
            writeln!(w, "{}\t{}\t{}\t{}", m.mtime, m.size, if m.is_dir { 1 } else { 0 }, p)?;
        }
        w.flush()?;
    }
    fs::rename(tmp, path)
}

/// 扫描一遍本机的根目录，完成后替换掉旧的索引（网络盘的条目保留，它们由各自的线程扫描）
fn build(inner: &Arc<Inner>, gen: u64) {
    let Some(cfg) = inner.cfg.lock().ok().and_then(|c| c.clone()) else { return };
    if inner.building.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut s) = inner.state.lock() {
        s.building = true;
        s.error = None;
    }
    inner.scanned.store(0, Ordering::Relaxed);
    ping(inner);

    let net_roots: Vec<PathBuf> = inner.net.read().map(|n| n.roots.iter().map(|r| r.path.clone()).collect()).unwrap_or_default();
    let alive = || inner.gen.load(Ordering::SeqCst) == gen;
    let mut map: HashMap<Box<str>, Meta> = HashMap::with_capacity(inner.map.read().map(|m| m.len()).unwrap_or(0) + 1024);
    let mut complete = true;
    for root in &cfg.roots {
        if net_roots.contains(root) {
            continue;
        }
        if !scan_dir(root, 0, &cfg, &mut map, inner, &alive) {
            complete = false;
            break;
        }
    }

    if alive() && complete {
        let built_at = now();
        let pending: Vec<PathBuf> = inner.pending.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
        let mut count = map.len();
        if let Ok(mut m) = inner.map.write() {
            // 网络盘的条目、没挂上的盘的条目留着
            let old = std::mem::take(&mut *m);
            for (k, v) in old {
                if keep_on_rebuild(&cfg, &net_roots, &k) {
                    map.entry(k).or_insert(v);
                }
            }
            count = map.len();
            *m = map;
        }
        if let Ok(m) = inner.map.read() {
            let _ = save_cache(&m, &cfg, built_at);
        }
        // 扫描期间发生的变化重新应用一遍
        inner.building.store(false, Ordering::SeqCst);
        for p in pending {
            apply_change(inner, p);
        }
        if let Ok(mut s) = inner.state.lock() {
            s.loaded = true;
            s.building = false;
            s.built_at = built_at;
            s.count = count;
            s.scanned = count;
            if count >= MAX_ENTRIES {
                s.error = Some(format!("文件太多，只索引了前 {} 个，建议在设置里排除一些目录", wan(MAX_ENTRIES)));
            }
        }
    } else {
        inner.building.store(false, Ordering::SeqCst);
        if let Ok(mut s) = inner.state.lock() {
            s.building = false;
        }
    }
    bump(inner);
}

/// 重新扫描本机文件时，旧索引里的这一条要不要留着
fn keep_on_rebuild(cfg: &IndexCfg, net_roots: &[PathBuf], key: &str) -> bool {
    if net_roots.iter().any(|r| under(key, &r.to_string_lossy())) {
        return true;
    }
    let owner = cfg.roots.iter().any(|r| under(key, &r.to_string_lossy()));
    // 不属于任何根目录：没挂上的 /Volumes 下的盘留着（挂上后马上能搜，然后重新扫描），其他的丢掉
    !owner && key.starts_with("/Volumes/")
}

/// root 被 other 覆盖：在 other 里面，而且中间没有会被跳过的目录
fn covered(root: &Path, other: &Path) -> bool {
    root != other
        && root.starts_with(other)
        && root.strip_prefix(other).is_ok_and(|rel| {
            rel.components().all(|c| {
                let s = c.as_os_str().to_string_lossy();
                !s.starts_with('.') && !SKIP_DIRS.iter().any(|d| s == *d)
            })
        })
}

// ───────────────────────── 挂载变化、网络盘 ─────────────────────────

/// 后台每隔几秒读一次挂载表（第一次启用索引时启动，一直运行）
fn start_monitor(inner: &Arc<Inner>) {
    if inner.monitor_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let inner = inner.clone();
    let _ = std::thread::Builder::new().name("raycn-mounts".into()).spawn(move || loop {
        std::thread::sleep(MOUNT_POLL);
        if inner.cfg.lock().map(|c| c.is_some()).unwrap_or(false) {
            refresh_mounts(&inner, false);
        }
    });
}

/// 读挂载表：更新实际扫描的根目录、网络盘状态、隐藏的结果、监听的目录；新连上的网络盘开始扫描。
/// 挂载表和配置都没变时只检查定时扫描
fn refresh_mounts(inner: &Arc<Inner>, force: bool) {
    let Ok(_guard) = inner.mount_lock.lock() else { return };
    let Some(cfg) = inner.cfg.lock().ok().and_then(|c| c.clone()) else { return };
    let gen = inner.gen.load(Ordering::SeqCst);
    let list = mounts::list();
    let mut sig: Vec<String> = list.iter().map(|m| format!("{}\u{1}{}", m.path.display(), m.fstype)).collect();
    sig.sort();
    let sig = format!("{}\u{2}{}", sig.join("\u{3}"), cfg.signature());

    let unchanged = inner.net.read().map(|n| n.known && n.sig == sig).unwrap_or(false);
    if unchanged && !force {
        rescan_due(inner, &cfg, gen);
        return;
    }

    // 1. 实际扫描的根目录：设置里的 + 自动加入的网络盘 + 索引目录里的其他挂载点（打开「进入挂载点」时）
    let mut roots: Vec<(PathBuf, bool)> = cfg.base_roots.iter().map(|r| (r.clone(), false)).collect();
    for m in &list {
        // lazydrive 网盘的挂载点不扫描：它的文件由 cloud.rs 直接读元数据搜索
        if m.path == Path::new("/") || m.path.starts_with("/System") || cfg.excludes(&m.path) || crate::cloud::is_cloud_path(&m.path) {
            continue;
        }
        let top_volume = m.path.parent() == Some(Path::new("/Volumes"));
        let auto_net = cfg.opts.auto_network && m.is_network() && top_volume;
        let nested = cfg.opts.cross_mounts && cfg.base_roots.iter().any(|b| covered(&m.path, b));
        if (auto_net || nested) && !roots.iter().any(|(r, _)| *r == m.path) {
            roots.push((m.path.clone(), true));
        }
    }
    // 同一块盘上被别的根目录覆盖的去掉（例如自动加入了 /Volumes/NAS，设置里又写了 /Volumes/NAS/资料）
    let same_disk = |a: &Path, b: &Path| {
        mounts::mount_of(&list, a).map(|m| &m.path) == mounts::mount_of(&list, b).map(|m| &m.path)
    };
    let all: Vec<PathBuf> = roots.iter().map(|(r, _)| r.clone()).collect();
    roots.retain(|(r, _)| !all.iter().any(|o| covered(r, o) && same_disk(r.as_path(), o.as_path())));

    // 2. 哪些根目录在网络盘上，连着没有
    let prev: Vec<NetRoot> = inner.net.read().map(|n| n.roots.clone()).unwrap_or_default();
    let mut net: Vec<NetRoot> = Vec::new();
    // 没挂上的外接硬盘又插上了：它是本机磁盘，要重新扫描本机文件
    let mut need_build = false;
    for (r, auto) in &roots {
        let old = prev.iter().find(|n| n.path == *r);
        let is_net = mounts::is_network_path(&list, r);
        let in_volumes = mounts::volume_name(r).is_some();
        // 以前是网络盘、现在挂载点不见了（例如 ~/Kiri 断开后变成普通的空文件夹）：按断开处理。
        // /Volumes 下的盘看挂载表就知道连没连着，不用这样判断
        let vanished = !is_net && old.is_some() && !in_volumes;
        if !is_net && old.is_some() && in_volumes {
            need_build = true;
        }
        if !is_net && !vanished {
            continue;
        }
        let online = is_net && mounts::is_available(&list, r);
        let kind = mounts::mount_of(&list, r)
            .filter(|m| m.is_network())
            .map(|m| m.kind_label().to_string())
            .or_else(|| old.map(|o| o.kind.clone()))
            .unwrap_or_else(|| "网络盘".into());
        net.push(NetRoot {
            path: r.clone(),
            kind,
            online,
            scanning: old.is_some_and(|o| o.scanning),
            last_scan: old.map(|o| o.last_scan).unwrap_or(0),
            auto: *auto,
        });
    }
    // 自动加入的盘断开了：留在列表里（显示「已断开」），结果隐藏；按现在的设置已经不会自动加入的就去掉
    for o in &prev {
        let still_wanted = (cfg.opts.auto_network && o.path.parent() == Some(Path::new("/Volumes")))
            || (cfg.opts.cross_mounts && cfg.base_roots.iter().any(|b| covered(&o.path, b)));
        if o.auto && still_wanted && !net.iter().any(|n| n.path == o.path) && !cfg.excludes(&o.path) {
            let mut gone = o.clone();
            gone.online = false;
            net.push(gone);
        }
    }

    let to_scan: Vec<PathBuf> = net
        .iter()
        .filter(|n| n.online && !n.scanning)
        .filter(|n| n.last_scan == 0 || !prev.iter().any(|o| o.path == n.path && o.online))
        .map(|n| n.path.clone())
        .collect();
    let volumes: HashSet<String> = list
        .iter()
        .filter(|m| m.path.parent() == Some(Path::new("/Volumes")))
        .filter_map(|m| m.path.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();
    let offline: Vec<String> = net.iter().filter(|n| !n.online).map(|n| dir_prefix(&n.path)).collect();
    let mount_points: Vec<String> = list
        .iter()
        .map(|m| m.path.to_string_lossy().to_string())
        .filter(|p| p != "/")
        .collect();
    let effective: Vec<PathBuf> = roots.into_iter().map(|(r, _)| r).collect();

    if inner.gen.load(Ordering::SeqCst) != gen {
        return;
    }
    if let Ok(mut c) = inner.cfg.lock() {
        if let Some(c) = c.as_mut() {
            c.roots = effective.clone();
            c.mount_points = mount_points;
        }
    }
    if let Ok(mut n) = inner.net.write() {
        n.known = true;
        n.volumes = volumes;
        n.offline = offline;
        n.roots = net.clone();
        n.sig = sig;
    }
    // 监听连着的根目录（断开的网络盘不监听）
    let watch: Vec<PathBuf> = effective
        .iter()
        .filter(|r| net.iter().find(|n| n.path == **r).map_or(true, |n| n.online))
        .cloned()
        .collect();
    update_watcher(inner, &watch);
    bump(inner);

    for r in to_scan {
        scan_net(inner, r, gen);
    }
    if need_build && !inner.building.load(Ordering::SeqCst) {
        let inner2 = inner.clone();
        std::thread::spawn(move || {
            lower_priority();
            build(&inner2, gen);
        });
    }
    rescan_due(inner, &cfg, gen);
}

/// 到时间了的网络盘重新扫描（补上别人改的文件）
fn rescan_due(inner: &Arc<Inner>, cfg: &IndexCfg, gen: u64) {
    // 0 = 不定时扫描；还没扫描过的（例如改了设置后）照样要扫
    let mins = cfg.opts.network_rescan_mins;
    let is_due = |last: u64| last == 0 || (mins > 0 && now().saturating_sub(last) >= mins.saturating_mul(60));
    let due: Vec<PathBuf> = inner
        .net
        .read()
        .map(|n| {
            n.roots
                .iter()
                .filter(|r| r.online && !r.scanning && is_due(r.last_scan))
                .map(|r| r.path.clone())
                .collect()
        })
        .unwrap_or_default();
    for r in due {
        scan_net(inner, r, gen);
    }
}

/// 标记网络盘是否正在扫描；返回 false = 已经在扫描了，或者不是网络盘
fn set_scanning(inner: &Inner, root: &Path, on: bool) -> bool {
    let Ok(mut n) = inner.net.write() else { return false };
    let Some(r) = n.roots.iter_mut().find(|r| r.path == root) else { return false };
    if on && r.scanning {
        return false;
    }
    r.scanning = on;
    if !on {
        r.last_scan = now();
    }
    true
}

/// 在单独的线程里扫描一个网络盘，完成后替换掉它原来的条目（断线卡住也只影响这个线程）
fn scan_net(inner: &Arc<Inner>, root: PathBuf, gen: u64) {
    if !set_scanning(inner, &root, true) {
        return;
    }
    ping(inner);
    let inner = inner.clone();
    let _ = std::thread::Builder::new().name("raycn-net-scan".into()).spawn(move || {
        lower_priority();
        let cfg = inner.cfg.lock().ok().and_then(|c| c.clone());
        let online = || {
            inner.gen.load(Ordering::SeqCst) == gen
                && inner.net.read().map(|n| n.roots.iter().any(|r| r.path == root && r.online)).unwrap_or(false)
        };
        let mut sub: HashMap<Box<str>, Meta> = HashMap::new();
        let ok = match &cfg {
            Some(cfg) => scan_dir(&root, 0, cfg, &mut sub, &inner, &online),
            None => false,
        };
        if ok && online() {
            let prefix = dir_prefix(&root);
            if let Ok(mut m) = inner.map.write() {
                m.retain(|k, _| !k.starts_with(prefix.as_str()));
                m.extend(sub);
            }
            let built_at = inner.state.lock().map(|s| s.built_at).unwrap_or(0);
            if let (Some(cfg), Ok(m)) = (&cfg, inner.map.read()) {
                let _ = save_cache(&m, cfg, built_at);
            }
            if let Ok(mut s) = inner.state.lock() {
                s.loaded = true;
            }
            set_scanning(&inner, &root, false);
        } else if let Ok(mut n) = inner.net.write() {
            // 没扫完（断开了 / 配置变了）：下次连上再扫
            if let Some(r) = n.roots.iter_mut().find(|r| r.path == root) {
                r.scanning = false;
            }
        }
        bump(&inner);
    });
}

/// 监听这些目录的文件变化（FSEvents）。在后台线程调用：注册网络路径时可能要等一会儿
fn update_watcher(inner: &Arc<Inner>, roots: &[PathBuf]) {
    let Ok(mut slot) = inner.watcher.lock() else { return };
    if slot.is_none() {
        let weak = Arc::downgrade(inner);
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Some(inner) = weak.upgrade() else { return };
            let Ok(ev) = res else { return };
            if ev.need_rescan() {
                // 变化太多，系统没法逐个告诉我们：重新扫描
                let gen = inner.gen.load(Ordering::SeqCst);
                if !inner.building.load(Ordering::SeqCst) {
                    let inner2 = inner.clone();
                    std::thread::spawn(move || {
                        lower_priority();
                        build(&inner2, gen);
                    });
                }
                return;
            }
            if ev.kind.is_access() {
                return;
            }
            for p in ev.paths {
                apply_change(&inner, p);
            }
        });
        match watcher {
            Ok(w) => *slot = Some(w),
            Err(e) => {
                if let Ok(mut s) = inner.state.lock() {
                    s.error = Some(format!("无法监听文件变化：{e}"));
                }
                return;
            }
        }
    }
    let Some(w) = slot.as_mut() else { return };
    let Ok(mut watched) = inner.watched.lock() else { return };
    for old in watched.clone() {
        if !roots.contains(&old) {
            let _ = w.unwatch(&old);
            watched.retain(|p| *p != old);
        }
    }
    for r in roots {
        if !watched.contains(r) && w.watch(r, RecursiveMode::Recursive).is_ok() {
            watched.push(r.clone());
        }
    }
}

/// 递归扫描目录（不跟随符号链接）。返回 false = 被取消
fn scan_dir(
    dir: &Path,
    depth: usize,
    cfg: &IndexCfg,
    map: &mut HashMap<Box<str>, Meta>,
    inner: &Inner,
    alive: &dyn Fn() -> bool,
) -> bool {
    if depth > MAX_DEPTH || map.len() >= MAX_ENTRIES {
        return true;
    }
    let Ok(rd) = fs::read_dir(dir) else { return true };
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in rd.flatten() {
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        let ps = path.to_string_lossy();
        if cfg.exclude_paths.iter().any(|p| ps.starts_with(p.as_str())) {
            continue;
        }
        let is_dir = ft.is_dir();
        if is_dir && cfg.skip_dir_name(&name) {
            continue;
        }
        let (mtime, size) = match entry.metadata() {
            Ok(m) => (secs(m.modified()), if is_dir { 0 } else { m.len() }),
            Err(_) => (0, 0),
        };
        let key: Box<str> = Box::from(&*ps);
        map.insert(key, make_meta(&name, mtime, size, is_dir));
        let n = inner.scanned.fetch_add(1, Ordering::Relaxed) + 1;
        if n % 2000 == 0 {
            if !alive() {
                return false;
            }
            if n % 20000 == 0 {
                ping(inner);
            }
        }
        // 别的盘的挂载点不进去（它要么是单独的根目录，要么按设置不索引）
        if is_dir && !ft.is_symlink() && !is_bundle(&name) && !cfg.mount_points.iter().any(|m| m.as_str() == &*ps) {
            subdirs.push(path);
        }
        if map.len() >= MAX_ENTRIES {
            return true;
        }
    }
    for d in subdirs {
        if !scan_dir(&d, depth + 1, cfg, map, inner, alive) {
            return false;
        }
    }
    true
}

/// 处理一个文件变化：存在就更新，不存在就删除（文件夹连同里面的内容）
fn apply_change(inner: &Inner, path: PathBuf) {
    // 先在锁里判断范围（~/Library 下的缓存文件变化非常频繁，不要每次都复制配置）
    let in_scope = match inner.cfg.lock() {
        Ok(g) => g.as_ref().is_some_and(|c| c.in_scope(&path)),
        Err(_) => false,
    };
    if !in_scope {
        return;
    }
    let Some(cfg) = inner.cfg.lock().ok().and_then(|c| c.clone()) else { return };
    if inner.building.load(Ordering::SeqCst) {
        if let Ok(mut p) = inner.pending.lock() {
            if p.len() < 100_000 {
                p.push(path.clone());
            }
        }
    }
    let key = path.to_string_lossy().to_string();
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let is_dir = meta.is_dir();
            if is_dir && cfg.skip_dir_name(&name) {
                return;
            }
            let entry = make_meta(&name, secs(meta.modified()), if is_dir { 0 } else { meta.len() }, is_dir);
            let is_new = {
                let Ok(mut m) = inner.map.write() else { return };
                if m.len() >= MAX_ENTRIES && !m.contains_key(key.as_str()) {
                    return;
                }
                m.insert(key.into(), entry).is_none()
            };
            // 新出现的文件夹（例如从别处移动进来）：把里面的内容也加进来
            if is_new && is_dir && !meta.file_type().is_symlink() && !is_bundle(&name) {
                let mut sub: HashMap<Box<str>, Meta> = HashMap::new();
                let alive = || true;
                scan_dir(&path, 0, &cfg, &mut sub, inner, &alive);
                if let Ok(mut m) = inner.map.write() {
                    m.extend(sub);
                }
            }
        }
        Err(_) => {
            let Ok(mut m) = inner.map.write() else { return };
            if let Some(old) = m.remove(key.as_str()) {
                if old.is_dir {
                    let prefix = format!("{key}/");
                    m.retain(|k, _| !k.starts_with(prefix.as_str()));
                }
            }
        }
    }
}

/// 主搜索里显示的文件：最相关、最近修改的排在前面
pub fn top_hits(mut hits: Vec<FileHit>, n: usize) -> Vec<FileHit> {
    hits.sort_by_cached_key(|h| (h.tier, is_noisy(&h.path), Reverse(h.mtime)));
    hits.truncate(n);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(name: &str) -> Meta {
        make_meta(name, 0, 0, false)
    }

    #[test]
    fn query_parsing() {
        let q = Query::parse("报告 .PDF #图片 2024");
        assert_eq!(q.words, vec!["报告", "2024"]);
        assert_eq!(q.exts, vec!["pdf"]);
        assert_eq!(q.kind, Some(KindFilter::Image));
        assert!(Query::parse("#文件夹").words.is_empty());
        // 不认识的 # 标签当普通关键词
        assert_eq!(Query::parse("#abc").words, vec!["#abc"]);
    }

    #[test]
    fn tiers() {
        let w = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let m = meta("简历2024.pdf");
        assert_eq!(match_tier(&w("简历2024"), "简历2024", "/a/简历2024.pdf", &m), Some(0));
        assert_eq!(match_tier(&w("简历"), "简历", "/a/简历2024.pdf", &m), Some(1));
        assert_eq!(match_tier(&w("2024"), "2024", "/a/简历2024.pdf", &m), Some(2));
        assert_eq!(match_tier(&w("jl"), "jl", "/a/简历2024.pdf", &m), Some(3));
        assert_eq!(match_tier(&w("jianli"), "jianli", "/a/简历2024.pdf", &m), Some(3));
        assert_eq!(match_tier(&w("工作 简历"), "工作 简历", "/a/工作/简历2024.pdf", &m), Some(4));
        assert_eq!(match_tier(&w("合同"), "合同", "/a/简历2024.pdf", &m), None);
        // 单个关键词不按路径匹配（否则整个文件夹的文件都会出来）
        assert_eq!(match_tier(&w("工作"), "工作", "/a/工作/简历2024.pdf", &m), None);
    }

    #[test]
    fn kinds() {
        assert!(KindFilter::Image.matches("a.heic", false));
        assert!(!KindFilter::Image.matches("a.pdf", false));
        assert!(KindFilter::Folder.matches("项目", true));
        assert!(!KindFilter::Folder.matches("xcode.app", true));
        assert!(KindFilter::App.matches("xcode.app", true));
        let q = Query::parse("x .pdf");
        assert!(q.accepts("x.pdf", false));
        assert!(!q.accepts("x.docx", false));
    }

    #[test]
    fn scope() {
        let mut cfg = IndexCfg::simple(vec![PathBuf::from("/Users/a")], vec!["tmp".into()], vec!["/Users/a/Movies".into()]);
        assert!(cfg.in_scope(Path::new("/Users/a/Documents/x.pdf")));
        assert!(!cfg.in_scope(Path::new("/Users/a/.git/x")));
        assert!(!cfg.in_scope(Path::new("/Users/a/Library/Caches/x")));
        assert!(!cfg.in_scope(Path::new("/Users/a/p/node_modules/x/y.js")));
        assert!(!cfg.in_scope(Path::new("/Users/a/p/tmp/y.txt")));
        assert!(!cfg.in_scope(Path::new("/Users/a/Movies/x.mov")));
        assert!(!cfg.in_scope(Path::new("/Users/a/Xcode.app/Contents/x")));
        assert!(cfg.in_scope(Path::new("/Users/a/Xcode.app")));
        assert!(!cfg.in_scope(Path::new("/tmp/x")));

        // 挂在个人文件夹里的别的盘：默认不算
        cfg.mount_points = vec!["/Users/a/Kiri".into(), "/Volumes/NAS".into()];
        assert!(!cfg.in_scope(Path::new("/Users/a/Kiri/x.pdf")));
        assert!(!cfg.in_scope(Path::new("/Users/a/Kiri")));
        assert!(cfg.in_scope(Path::new("/Users/a/Kirin.txt")));
        // 它自己是根目录时就算
        cfg.roots.push(PathBuf::from("/Users/a/Kiri"));
        assert!(cfg.in_scope(Path::new("/Users/a/Kiri/x.pdf")));

        // iCloud 云盘作为单独的根目录
        let cfg2 = IndexCfg::simple(
            vec![PathBuf::from("/Users/a"), PathBuf::from("/Users/a/Library/Mobile Documents/com~apple~CloudDocs")],
            vec![],
            vec![],
        );
        assert!(cfg2.in_scope(Path::new("/Users/a/Library/Mobile Documents/com~apple~CloudDocs/简历.pdf")));
        assert!(!cfg2.in_scope(Path::new("/Users/a/Library/Caches/x")));
    }

    #[test]
    fn hidden_results() {
        let mut n = NetState::default();
        // 还没读过挂载表：什么都不隐藏
        assert!(!n.hidden("/Volumes/NAS/a.pdf"));
        n.known = true;
        n.volumes.insert("Work".into());
        n.offline.push("/Users/a/Kiri/".into());
        assert!(n.hidden("/Volumes/NAS/a.pdf"));
        assert!(!n.hidden("/Volumes/Work/a.pdf"));
        assert!(n.hidden("/Users/a/Kiri/x"));
        assert!(!n.hidden("/Users/a/Kirin.txt"));
        assert!(!n.hidden("/Users/a/Documents/x"));
    }

    #[test]
    fn keep_network_entries_on_rebuild() {
        let cfg = IndexCfg::simple(vec![PathBuf::from("/Users/a"), PathBuf::from("/Volumes/NAS")], vec![], vec![]);
        let net = vec![PathBuf::from("/Volumes/NAS")];
        assert!(keep_on_rebuild(&cfg, &net, "/Volumes/NAS/资料/a.pdf"));
        assert!(!keep_on_rebuild(&cfg, &net, "/Users/a/Documents/x"));
        // 没挂上的盘留着，不属于任何根目录的其他路径丢掉
        assert!(keep_on_rebuild(&cfg, &net, "/Volumes/Backup/x"));
        assert!(!keep_on_rebuild(&cfg, &net, "/opt/x"));
        assert!(under("/a/b", "/a"));
        assert!(under("/a", "/a"));
        assert!(!under("/ab", "/a"));
        assert!(under("/a/b", "/a/"));
    }
}
