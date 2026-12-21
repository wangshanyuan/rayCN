//! 文件搜索（后台线程，不阻塞界面）
//!
//! 1. 自建索引（file_index.rs）：毫秒级按文件名搜索，支持拼音、多关键词、按文件夹匹配
//! 2. Spotlight：`mdfind 'kMDItemFSName == "*关键词*"cd && …'`，补充索引范围外的文件（外接硬盘等）
//! 3. 索引还没建好时：直接扫描磁盘（广度优先、限时 2.5 秒）
//! 4. 全文模式（fc 关键词）：`mdfind 关键词`，搜索文件内容和元数据
//!
//! 筛选：`.pdf` 按扩展名，`#图片` `#文档` `#视频` `#音频` `#压缩包` `#代码` `#文件夹` `#应用` 按类型。
//! 排序在界面线程完成（默认按修改时间，新的在前），切换排序不需要重新搜索。

use std::cmp::Reverse;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use eframe::egui;

use crate::file_index::{FileIndex, Query, SKIP_DIRS};

/// 单次 mdfind 最多读取的结果数（足够大，基本等于不限制）
const MDFIND_LIMIT: usize = 20_000;
/// 主搜索里索引还没建好时，mdfind 最多读取的结果数
const QUICK_MDFIND_LIMIT: usize = 300;
const WALK_BUDGET: Duration = Duration::from_millis(2500);
const WALK_MAX_ENTRIES: usize = 400_000;
const WALK_MAX_DEPTH: usize = 12;
const WALK_MAX_HITS: usize = 5_000;
const DEBOUNCE: Duration = Duration::from_millis(160);
const QUICK_DEBOUNCE: Duration = Duration::from_millis(120);

/// 这些扩展名的文件夹是「包」（应用、图库等），不进入内部扫描
const BUNDLE_EXTS: &[&str] = &[
    "app", "framework", "bundle", "photoslibrary", "musiclibrary", "tvlibrary", "imovielibrary",
    "fcpbundle", "logicx", "band", "xcodeproj", "xcworkspace", "xcassets", "kext", "plugin",
    "appex", "lproj", "pkg", "mpkg", "sparsebundle", "photolibrary", "rtfd", "playground",
];

/// 系统 / 缓存 / 隐藏目录：仍然显示，但排在普通文件后面
const NOISY: &[&str] = &[
    "/Library/", "/System/", "/private/", "/usr/", "/opt/", "/node_modules/", "/target/",
    "/DerivedData/", "/__pycache__/", "/.",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// 按文件名（f 关键词）
    Name,
    /// 按文件内容（fc 关键词）
    Content,
    /// 主搜索里顺带显示的文件：只用索引（索引没建好时用少量 mdfind 结果）
    Quick,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Modified,
    Relevance,
}

impl Sort {
    pub fn from_config(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "relevance" | "name" | "相关度" => Sort::Relevance,
            _ => Sort::Modified,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Sort::Modified => Sort::Relevance,
            Sort::Relevance => Sort::Modified,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sort::Modified => "按修改时间（新→旧）",
            Sort::Relevance => "按名称相关度",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileHit {
    pub path: PathBuf,
    /// 修改时间（Unix 秒）
    pub mtime: u64,
    /// 文件大小（字节），文件夹为 0
    pub size: u64,
    pub is_dir: bool,
    /// 匹配等级（越小越相关，见 file_index::match_tier）；Spotlight / 扫描的结果为 5
    pub tier: u8,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub hits: Vec<FileHit>,
    /// 所有来源都已经搜索完
    pub done: bool,
    /// 结果太多被截断
    pub truncated: bool,
    /// 磁盘扫描因超时 / 数量上限提前结束
    pub walk_partial: bool,
    /// 结果里有来自自建索引的
    pub from_index: bool,
}

#[derive(Default)]
struct Store {
    version: u64,
    key: String,
    snap: Snapshot,
}

pub struct FileSearcher {
    gen: Arc<AtomicU64>,
    store: Arc<Mutex<Store>>,
    last_key: String,
    roots: Arc<Vec<PathBuf>>,
    fallback_scan: bool,
    index: Arc<FileIndex>,
}

fn key_of(mode: Mode, q: &str) -> String {
    format!("{mode:?}\u{0}{q}")
}

impl FileSearcher {
    pub fn new(roots: Vec<PathBuf>, fallback_scan: bool, index: Arc<FileIndex>) -> Self {
        Self {
            gen: Arc::new(AtomicU64::new(0)),
            store: Arc::new(Mutex::new(Store::default())),
            last_key: String::new(),
            roots: Arc::new(roots),
            fallback_scan,
            index,
        }
    }

    /// 让下一次 search 重新搜索（索引更新后调用）
    pub fn invalidate(&mut self) {
        self.last_key.clear();
    }

    /// 发起搜索（同一个关键词不会重复搜索；新的搜索会让旧的作废）
    pub fn search(&mut self, q: &str, mode: Mode, ctx: &egui::Context) {
        let key = key_of(mode, q);
        if key == self.last_key {
            return;
        }
        self.last_key = key.clone();

        let my_gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let gen = self.gen.clone();
        let store = self.store.clone();
        let roots = self.roots.clone();
        let fallback = self.fallback_scan;
        let index = self.index.clone();
        let ctx = ctx.clone();
        let q = q.to_string();

        std::thread::spawn(move || {
            let alive = || gen.load(Ordering::SeqCst) == my_gen;
            let publish = |snap: &Snapshot| {
                if !alive() {
                    return;
                }
                if let Ok(mut s) = store.lock() {
                    s.version += 1;
                    s.key = key.clone();
                    s.snap = snap.clone();
                }
                ctx.request_repaint();
            };

            // 简单防抖：用户还在输入就不搜
            std::thread::sleep(if mode == Mode::Quick { QUICK_DEBOUNCE } else { DEBOUNCE });
            if !alive() {
                return;
            }

            let query = Query::parse(&q);
            let mut snap = Snapshot::default();
            if query.is_empty() {
                snap.done = true;
                publish(&snap);
                return;
            }

            match mode {
                Mode::Content => {
                    let words = query.words.join(" ");
                    if !words.is_empty() {
                        let (paths, truncated) = run_mdfind(&words, MDFIND_LIMIT, &alive);
                        let mut seen = HashSet::new();
                        add_paths(&mut snap, paths, &query, &mut seen);
                        snap.truncated = truncated;
                    }
                    snap.done = true;
                    publish(&snap);
                }
                Mode::Quick => {
                    if index.is_ready() {
                        let (hits, truncated) = index.search(&query);
                        snap.hits = hits;
                        snap.truncated = truncated;
                        snap.from_index = true;
                    } else if !query.words.is_empty() {
                        let (paths, _) = run_mdfind(&name_query(&query.words), QUICK_MDFIND_LIMIT, &alive);
                        let mut seen = HashSet::new();
                        add_paths(&mut snap, paths, &query, &mut seen);
                    }
                    add_cloud(&mut snap, &query);
                    snap.done = true;
                    publish(&snap);
                }
                Mode::Name => {
                    let mut seen: HashSet<PathBuf> = HashSet::new();
                    let ready = index.is_ready();

                    // 1. 自建索引（马上出结果）
                    if ready {
                        let (hits, truncated) = index.search(&query);
                        for h in &hits {
                            seen.insert(h.path.clone());
                        }
                        snap.hits = hits;
                        snap.truncated = truncated;
                        snap.from_index = true;
                        publish(&snap);
                    }

                    // 1.5 lazydrive 网盘（只读本地的元数据，不访问网络）
                    if add_cloud_seen(&mut snap, &query, &mut seen) {
                        publish(&snap);
                    }

                    // 2. Spotlight 补充（只按类型筛选、没有关键词时跳过）
                    if !query.words.is_empty() && alive() {
                        let (paths, truncated) = run_mdfind(&name_query(&query.words), MDFIND_LIMIT, &alive);
                        if !alive() {
                            return;
                        }
                        add_paths(&mut snap, paths, &query, &mut seen);
                        snap.truncated |= truncated;
                    }

                    // 3. 索引没建好时，直接扫描磁盘
                    let walk_needed = !ready && fallback && !query.words.is_empty();
                    snap.done = !walk_needed;
                    publish(&snap);
                    if !walk_needed {
                        return;
                    }
                    let complete = walk(&roots, &query, &alive, &mut seen, &mut snap, &publish);
                    if !alive() {
                        return;
                    }
                    snap.done = true;
                    snap.walk_partial = !complete;
                    publish(&snap);
                }
            }
        });
    }

    /// 结果版本号，每次有新结果都会增加，用于检测是否需要刷新界面
    pub fn version(&self) -> u64 {
        self.store.lock().map(|s| s.version).unwrap_or(0)
    }

    /// 返回某关键词的结果；None 表示还在搜索
    pub fn results_for(&self, q: &str, mode: Mode) -> Option<Snapshot> {
        let s = self.store.lock().ok()?;
        if s.key == key_of(mode, q) {
            Some(s.snap.clone())
        } else {
            None
        }
    }
}

/// lazydrive 网盘里的文件最多取多少个
const CLOUD_LIMIT: usize = 20_000;

/// 加入 lazydrive 网盘里匹配的文件（见 cloud.rs），返回有没有新结果
fn add_cloud_seen(snap: &mut Snapshot, q: &Query, seen: &mut HashSet<PathBuf>) -> bool {
    let (hits, truncated) = crate::cloud::search(q, CLOUD_LIMIT);
    let mut added = false;
    for h in hits {
        if seen.insert(h.path.clone()) {
            snap.hits.push(h);
            added = true;
        }
    }
    snap.truncated |= truncated;
    added
}

fn add_cloud(snap: &mut Snapshot, q: &Query) {
    let mut seen: HashSet<PathBuf> = snap.hits.iter().map(|h| h.path.clone()).collect();
    add_cloud_seen(snap, q, &mut seen);
}

/// 把路径列表加入结果（去重、按扩展名 / 类型筛选）
fn add_paths(snap: &mut Snapshot, paths: Vec<PathBuf>, q: &Query, seen: &mut HashSet<PathBuf>) {
    for p in paths {
        if seen.contains(&p) {
            continue;
        }
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let Some(h) = stat(p.clone()) else { continue };
        if !q.accepts(&name, h.is_dir) {
            continue;
        }
        seen.insert(p);
        snap.hits.push(h);
    }
}

/// Spotlight 查询语法中需要转义的字符
fn escape(w: &str) -> String {
    let mut s = String::new();
    for c in w.chars() {
        if matches!(c, '"' | '\\' | '*' | '?') {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// 文件名同时包含所有关键词（c = 忽略大小写，d = 忽略变音符号）
fn name_query(words: &[String]) -> String {
    words
        .iter()
        .map(|w| format!("kMDItemFSName == \"*{}*\"cd", escape(w)))
        .collect::<Vec<_>>()
        .join(" && ")
}

fn run_mdfind(query: &str, limit: usize, alive: &dyn Fn() -> bool) -> (Vec<PathBuf>, bool) {
    let mut paths = Vec::new();
    let mut truncated = false;
    let Ok(mut child) = Command::new("mdfind")
        .arg(query)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return (paths, false);
    };
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if !alive() {
                break;
            }
            if !line.is_empty() {
                paths.push(PathBuf::from(line));
            }
            if paths.len() >= limit {
                truncated = true;
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    (paths, truncated)
}

/// 读取修改时间和大小；文件已不存在（索引过期）时返回 None
fn stat(path: PathBuf) -> Option<FileHit> {
    let meta = fs::metadata(&path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let is_dir = meta.is_dir();
    Some(FileHit {
        path,
        mtime,
        size: if is_dir { 0 } else { meta.len() },
        is_dir,
        tier: 5,
    })
}

pub fn is_bundle(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| BUNDLE_EXTS.iter().any(|b| b.eq_ignore_ascii_case(ext)))
}

/// 广度优先扫描（浅层目录优先，限时）。返回 true 表示完整扫描完毕
fn walk(
    roots: &[PathBuf],
    q: &Query,
    alive: &dyn Fn() -> bool,
    seen: &mut HashSet<PathBuf>,
    snap: &mut Snapshot,
    publish: &dyn Fn(&Snapshot),
) -> bool {
    let start = Instant::now();
    let mut last_publish = Instant::now();
    let mut queue: VecDeque<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    // 不进入别的盘的挂载点（网络盘慢，断线时还可能卡住）
    let mount_points: HashSet<PathBuf> = crate::mounts::list()
        .into_iter()
        .map(|m| m.path)
        .filter(|p| p != Path::new("/"))
        .collect();
    let mut visited = 0usize;
    let mut found = 0usize;

    while let Some((dir, depth)) = queue.pop_front() {
        if !alive() {
            return false;
        }
        if start.elapsed() > WALK_BUDGET || visited > WALK_MAX_ENTRIES || found > WALK_MAX_HITS {
            return false;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut new_hits = false;

        for entry in rd.flatten() {
            visited += 1;
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            // file_type 不跟随符号链接，避免循环
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();

            let lower = name.to_lowercase();
            if q.words.iter().all(|w| lower.contains(w.as_str())) && q.accepts(&lower, ft.is_dir()) && !seen.contains(&path) {
                seen.insert(path.clone());
                if let Some(h) = stat(path.clone()) {
                    snap.hits.push(h);
                    found += 1;
                    new_hits = true;
                }
            }

            if ft.is_dir() && depth < WALK_MAX_DEPTH && !SKIP_DIRS.iter().any(|s| *s == &*name) && !is_bundle(&name) && !mount_points.contains(&path) {
                queue.push_back((path, depth + 1));
            }
        }

        // 每 300ms 把新找到的文件推给界面
        if new_hits && last_publish.elapsed() > Duration::from_millis(300) {
            publish(snap);
            last_publish = Instant::now();
        }
    }
    true
}

pub fn is_noisy(p: &Path) -> bool {
    let s = p.to_string_lossy();
    // iCloud 云盘、Dropbox / OneDrive / Google 云端硬盘 在 ~/Library 下，但它们是用户文件
    if s.contains("/Library/Mobile Documents/") || s.contains("/Library/CloudStorage/") {
        return false;
    }
    NOISY.iter().any(|n| s.contains(n))
}

/// 相关度：匹配等级优先，其次文件名完全匹配 / 前缀匹配，系统目录靠后，路径短的优先（越小越靠前）
fn rank(h: &FileHit, q: &str) -> i64 {
    let p = &h.path;
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let stem = p
        .file_stem()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let words = Query::parse(q).words;
    let joined = words.join(" ");
    let first = words.first().map(String::as_str).unwrap_or("");

    let mut r = i64::from(h.tier.min(5)) * 60;
    if !joined.is_empty() && (name == joined || stem == joined) {
        r -= 300;
    } else if !first.is_empty() && name.starts_with(first) {
        r -= 100;
    }
    if is_noisy(p) {
        r += 400;
    }
    r + (p.as_os_str().len() as i64) / 8
}

/// 排序。修改时间模式下，系统 / 缓存目录里的文件排在普通文件之后
/// （否则缓存文件总是「刚刚修改」，会挤满前几页）
pub fn sort_hits(hits: &mut [FileHit], sort: Sort, q: &str) {
    match sort {
        Sort::Modified => hits.sort_by_cached_key(|h| (is_noisy(&h.path), Reverse(h.mtime))),
        Sort::Relevance => hits.sort_by_cached_key(|h| (rank(h, q), Reverse(h.mtime))),
    }
}

/// "3 小时前"、"昨天"、"5 天前"…
pub fn ago(now: u64, t: u64) -> String {
    if t == 0 {
        return "未知时间".into();
    }
    let d = now.saturating_sub(t);
    const DAY: u64 = 86_400;
    match d {
        0..=59 => "刚刚".into(),
        60..=3_599 => format!("{} 分钟前", d / 60),
        3_600..=86_399 => format!("{} 小时前", d / 3_600),
        _ if d < 2 * DAY => "昨天".into(),
        _ if d < 30 * DAY => format!("{} 天前", d / DAY),
        _ if d < 365 * DAY => format!("{} 个月前", d / (30 * DAY)),
        _ => format!("{} 年前", d / (365 * DAY)),
    }
}

/// "2.3 MB"
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, mtime: u64) -> FileHit {
        FileHit {
            path: path.into(),
            mtime,
            size: 0,
            is_dir: false,
            tier: 5,
        }
    }

    #[test]
    fn query_escape() {
        let q = name_query(&["简历".into(), "a\"b*".into()]);
        assert_eq!(q, r#"kMDItemFSName == "*简历*"cd && kMDItemFSName == "*a\"b\**"cd"#);
    }

    #[test]
    fn noisy() {
        assert!(is_noisy(Path::new("/Users/a/Library/Caches/x.log")));
        assert!(is_noisy(Path::new("/Users/a/proj/.git/HEAD")));
        assert!(!is_noisy(Path::new("/Users/a/Library/Mobile Documents/com~apple~CloudDocs/简历.pdf")));
        assert!(!is_noisy(Path::new("/Users/a/Documents/简历.pdf")));
    }

    #[test]
    fn sort_by_mtime() {
        let mut v = vec![hit("/Users/a/old.txt", 10), hit("/Users/a/Library/Caches/new.txt", 99), hit("/Users/a/new.txt", 50)];
        sort_hits(&mut v, Sort::Modified, "txt");
        let order: Vec<_> = v.iter().map(|h| h.mtime).collect();
        assert_eq!(order, vec![50, 10, 99]);
    }

    #[test]
    fn relevance_prefers_exact() {
        let mut v = vec![hit("/Users/a/x/我的简历.pdf", 99), hit("/Users/a/简历.pdf", 1)];
        sort_hits(&mut v, Sort::Relevance, "简历");
        assert_eq!(v[0].path, PathBuf::from("/Users/a/简历.pdf"));
    }

    #[test]
    fn bundles() {
        assert!(is_bundle("Photos Library.photoslibrary"));
        assert!(is_bundle("Xcode.app"));
        assert!(!is_bundle("v1.2"));
        assert!(!is_bundle("我的文件夹"));
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2 * 1024 * 1024 + 300_000), "2.3 MB");
    }
}
