//! 本地知识库：在 Markdown 文件夹（LLM Wiki / Obsidian 库 / 任意笔记文件夹）里检索，给 AI 对话提供资料
//!
//! 做法：每次提问时多线程并行扫描所有 Markdown 文件（读文件走系统缓存，2000 多个文件、上百 MB 文本一般零点几秒），
//! 按标题切成小段，用 BM25 给每段打分，取最相关的几段发给大模型。不需要建索引、不占磁盘，笔记改了马上生效。
//!
//! - 中文：去掉「怎么、如何、的、吗」这类词，按相邻两个字（二元组）匹配；英文和数字按单词匹配
//! - 标题、小节标题、标签、路径里出现关键词额外加分；导航页（MOC、索引）降权
//! - 读取 frontmatter 里的 title、tags、aliases；`[[链接|显示文字]]` 只保留文字；去掉图片、base64 数据
//! - Obsidian 库里的文件用 obsidian:// 链接打开
//! - 网络盘上的知识库：先按修改时间同步到本机缓存（~/Library/Caches/raycast-cn/kb-mirror），只复制改过的文件，
//!   检索时读本机缓存，不用每次都从网络读；网络盘断开时照样用缓存检索

use std::cmp::Ordering as CmpOrdering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;

use crate::config::Config;
use crate::mounts;

/// 单个文件超过这个大小就不读（一般是导出的超大文档）
const MAX_FILE_BYTES: u64 = 24 * 1024 * 1024;
/// 每段最多多少字（超过就在空行处切开）
const CHUNK_SOFT: usize = 900;
const CHUNK_HARD: usize = 1600;
/// 文件列表缓存多久
const LIST_TTL: Duration = Duration::from_secs(60);
const MAX_FILES: usize = 50_000;
const BM25_K1: f32 = 1.2;
const BM25_B: f32 = 0.6;
const AVG_CHUNK: f32 = 600.0;
/// 网络盘上的知识库多久和本机缓存同步一次
const SYNC_EVERY: Duration = Duration::from_secs(300);

/// 检索设置（从 Config 取）
#[derive(Clone, Debug, PartialEq)]
pub struct KbSettings {
    pub roots: Vec<PathBuf>,
    /// 排除：目录名（如 "10-个人生活"）或路径（含 /）
    pub exclude: Vec<String>,
    /// 最多引用几段
    pub top_k: usize,
    /// 引用资料最多多少字
    pub max_chars: usize,
    /// 同一个文件最多引用几段
    pub per_file: usize,
}

impl KbSettings {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            roots: resolve_roots(&cfg.kb_paths),
            exclude: cfg.kb_exclude.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            top_k: cfg.kb_top_k.clamp(1, 20),
            max_chars: cfg.kb_max_chars.clamp(1000, 40_000),
            per_file: 2,
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.roots.is_empty()
    }
}

fn expand_home(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(s)
}

pub fn resolve_roots(paths: &[String]) -> Vec<PathBuf> {
    paths
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(expand_home)
        .collect()
}

/// 本机 Obsidian 打开过的库（读 ~/Library/Application Support/obsidian/obsidian.json）
pub fn obsidian_vaults() -> Vec<PathBuf> {
    let Some(dir) = dirs::config_dir() else { return Vec::new() };
    let Ok(text) = fs::read_to_string(dir.join("obsidian").join("obsidian.json")) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut out: Vec<(i64, PathBuf)> = Vec::new();
    if let Some(obj) = v["vaults"].as_object() {
        for vault in obj.values() {
            if let Some(p) = vault["path"].as_str() {
                let p = PathBuf::from(p);
                if p.is_dir() {
                    out.push((vault["ts"].as_i64().unwrap_or(0), p));
                }
            }
        }
    }
    // 最近打开的在前
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, p)| p).collect()
}

// ───────────────────────── 分词 ─────────────────────────

fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' |
        '\u{3040}'..='\u{30FF}' | '\u{AC00}'..='\u{D7AF}')
}

/// 提问里常见、但对检索没用的词（长的在前，先去掉长的）。
/// 单字只放几乎不会出现在专业词里的虚词，避免把「下载」「使用」「存在」这类词拆坏
const CJK_STOP: &[&str] = &[
    "请问一下", "告诉我", "介绍一下", "解释一下", "说明一下", "帮我看看", "帮我查", "有没有", "有哪些", "是什么", "为什么", "怎么样",
    "怎么办", "是不是", "能不能", "可不可以", "什么样", "怎么做", "怎样", "怎么", "什么", "如何", "哪些", "哪个", "哪里", "是否",
    "可以", "能否", "请问", "一下", "我们", "你们", "他们", "这个", "那个", "这些", "那些", "一个", "需要", "应该", "一般", "关于",
    "以及", "或者", "还是", "的", "了", "吗", "呢", "吧", "啊", "呀", "嘛", "我", "你", "是", "和", "与", "及", "或",
];

const EN_STOP: &[&str] = &[
    "the", "a", "an", "how", "what", "why", "is", "are", "to", "of", "and", "or", "in", "on", "for", "do", "does", "i", "me", "my",
    "can", "with", "about", "it", "this", "that", "be", "please",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Terms {
    /// 检索词（小写）：英文单词、中文二元组
    pub terms: Vec<String>,
    /// 连续的中文词组（3 个字以上）或多个单词，整体出现时加分
    pub phrases: Vec<String>,
}

pub fn query_terms(q: &str) -> Terms {
    let mut text = q.to_lowercase();
    // 去掉标点
    text = text
        .chars()
        .map(|c| if c.is_alphanumeric() || is_cjk(c) || matches!(c, '.' | '-' | '_' | '+' | '#') { c } else { ' ' })
        .collect();
    let mut terms: Vec<String> = Vec::new();
    let mut phrases: Vec<String> = Vec::new();
    let push = |v: &mut Vec<String>, s: String| {
        if !v.contains(&s) {
            v.push(s);
        }
    };

    // 拆成中文段和英文段
    let mut segs: Vec<(bool, String)> = Vec::new();
    for c in text.chars() {
        let cjk = is_cjk(c);
        let c = if c.is_whitespace() { ' ' } else { c };
        match segs.last_mut() {
            Some((k, s)) if *k == cjk && c != ' ' => s.push(c),
            _ if c == ' ' => segs.push((false, String::new())),
            _ => segs.push((cjk, c.to_string())),
        }
    }
    for (cjk, seg) in segs {
        if seg.is_empty() {
            continue;
        }
        if !cjk {
            let w = seg.trim_matches(|c: char| matches!(c, '.' | '-' | '_'));
            if w.chars().count() >= 2 && !EN_STOP.contains(&w) {
                push(&mut terms, w.to_string());
            } else if w.chars().all(|c| c.is_ascii_digit()) && !w.is_empty() {
                push(&mut terms, w.to_string());
            }
            continue;
        }
        // 中文：先按停用词切开
        let mut s = seg.clone();
        for stop in CJK_STOP {
            s = s.replace(stop, " ");
        }
        for run in s.split(' ').filter(|r| !r.is_empty()) {
            let chars: Vec<char> = run.chars().collect();
            if chars.len() == 1 {
                // 单个字只有在整个问题就这一个字时才用
                if q.trim().chars().count() == 1 {
                    push(&mut terms, run.to_string());
                }
                continue;
            }
            for w in chars.windows(2) {
                push(&mut terms, w.iter().collect());
            }
            if chars.len() >= 3 {
                push(&mut phrases, run.to_string());
            }
        }
    }
    // 太多检索词的话只保留前 24 个
    terms.truncate(24);
    Terms { terms, phrases }
}

// ───────────────────────── 解析 Markdown ─────────────────────────

#[derive(Clone, Debug, Default)]
struct DocMeta {
    title: String,
    tags: Vec<String>,
    aliases: Vec<String>,
}

/// 读取 frontmatter，返回 (元数据, 正文开始的位置)
fn parse_frontmatter(text: &str) -> (DocMeta, usize) {
    let mut meta = DocMeta::default();
    let rest = match text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) {
        Some(r) => r,
        None => return (meta, 0),
    };
    let Some(end) = rest.find("\n---") else { return (meta, 0) };
    let fm = &rest[..end];
    let body_start = text.len() - rest.len() + end + 4;
    let body_start = text[body_start..].find('\n').map(|i| body_start + i + 1).unwrap_or(text.len());

    let clean = |s: &str| s.trim().trim_matches(|c| c == '"' || c == '\'').trim_start_matches('#').trim().to_string();
    let mut list_key: Option<&str> = None;
    for line in fm.lines() {
        let t = line.trim_end();
        if let Some(item) = t.trim_start().strip_prefix("- ") {
            match list_key {
                Some("tags") => meta.tags.push(clean(item)),
                Some("aliases") => meta.aliases.push(clean(item)),
                _ => {}
            }
            continue;
        }
        list_key = None;
        let Some((k, v)) = t.split_once(':') else { continue };
        let key = k.trim();
        let v = v.trim();
        let values = |v: &str| -> Vec<String> {
            v.trim_start_matches('[')
                .trim_end_matches(']')
                .split(',')
                .map(clean)
                .filter(|s| !s.is_empty())
                .collect()
        };
        match key {
            "title" if !v.is_empty() => meta.title = clean(v),
            "tags" | "tag" => {
                if v.is_empty() {
                    list_key = Some("tags");
                } else {
                    meta.tags.extend(values(v));
                }
            }
            "aliases" | "alias" => {
                if v.is_empty() {
                    list_key = Some("aliases");
                } else {
                    meta.aliases.extend(values(v));
                }
            }
            _ => {}
        }
    }
    (meta, body_start)
}

/// 清理一行：去掉图片、把 [[链接|文字]] 换成文字、去掉 HTML 标签
fn clean_line(line: &str) -> String {
    // base64 等没有空格的超长一行
    if line.len() > 3000 && !line.contains(' ') {
        return String::new();
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("![[") {
            rest = r.find("]]").map(|i| &r[i + 2..]).unwrap_or("");
            continue;
        }
        if let Some(r) = rest.strip_prefix("![") {
            // ![alt](url)
            if let Some(i) = r.find("](") {
                if let Some(j) = r[i + 2..].find(')') {
                    rest = &r[i + 2 + j + 1..];
                    continue;
                }
            }
        }
        if let Some(r) = rest.strip_prefix("[[") {
            if let Some(i) = r.find("]]") {
                let inner = &r[..i];
                let shown = inner.rsplit_once('|').map(|(_, b)| b).unwrap_or(inner);
                let shown = shown.split_once('#').map(|(a, _)| a).unwrap_or(shown);
                out.push_str(shown);
                rest = &r[i + 2..];
                continue;
            }
        }
        if rest.starts_with("<img") || rest.starts_with("<br") || rest.starts_with("</") || rest.starts_with("<div") || rest.starts_with("<span") {
            if let Some(i) = rest.find('>') {
                rest = &rest[i + 1..];
                continue;
            }
        }
        let Some(c) = rest.chars().next() else { break };
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[derive(Clone, Debug)]
struct Chunk {
    heading: String,
    text: String,
}

/// 按标题切段（代码块里的 # 不算标题）
fn chunk_markdown(body: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let heading_of = |stack: &[(usize, String)]| stack.iter().map(|(_, h)| h.as_str()).collect::<Vec<_>>().join(" › ");
    let flush = |cur: &mut String, stack: &[(usize, String)], chunks: &mut Vec<Chunk>| {
        let t = cur.trim();
        if t.chars().count() >= 12 {
            chunks.push(Chunk {
                heading: heading_of(stack),
                text: t.to_string(),
            });
        }
        cur.clear();
    };

    for raw in body.lines() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            cur.push_str(raw);
            cur.push('\n');
            continue;
        }
        if !in_code && trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|c| *c == '#').count();
            let title = trimmed[level..].trim();
            if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') && !title.is_empty() {
                flush(&mut cur, &stack, &mut chunks);
                while stack.last().is_some_and(|(l, _)| *l >= level) {
                    stack.pop();
                }
                stack.push((level, clean_line(title)));
                continue;
            }
        }
        let line = if in_code { raw.to_string() } else { clean_line(raw) };
        let n = cur.chars().count();
        // 段落边界：在空行处切；太长了强制切
        if (n >= CHUNK_SOFT && line.trim().is_empty() && !in_code) || n >= CHUNK_HARD {
            flush(&mut cur, &stack, &mut chunks);
        }
        if line.trim().is_empty() && cur.is_empty() {
            continue;
        }
        cur.push_str(&line);
        cur.push('\n');
    }
    flush(&mut cur, &stack, &mut chunks);
    chunks
}

// ───────────────────────── 文件列表 ─────────────────────────

#[derive(Clone, Debug)]
struct FileEntry {
    /// 原来的路径（显示、打开都用它）
    path: PathBuf,
    /// 实际读取的文件：本机的就是 path，网络盘上的是本机缓存里的副本
    read: PathBuf,
    /// 所在的知识库根目录
    root: usize,
    mtime: u64,
    size: u64,
}

struct FileList {
    key: String,
    at: Instant,
    files: Arc<Vec<FileEntry>>,
}

static LIST: Mutex<Option<FileList>> = Mutex::new(None);

fn excluded(name: &str, path: &Path, exclude: &[String]) -> bool {
    exclude.iter().any(|e| {
        if e.contains('/') {
            path.starts_with(expand_home(e))
        } else {
            name == e
        }
    })
}

fn walk(dir: &Path, root: usize, exclude: &[String], out: &mut Vec<FileEntry>, depth: usize) {
    if depth > 30 || out.len() >= MAX_FILES {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = e.path();
        if excluded(&name, &path, exclude) {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            walk(&path, root, exclude, out, depth + 1);
        } else if ft.is_file() {
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if ext == "md" || ext == "markdown" {
                let (size, mtime) = e.metadata().map(|m| (m.len(), secs(m.modified()))).unwrap_or((0, 0));
                if size > 0 && size <= MAX_FILE_BYTES {
                    out.push(FileEntry {
                        read: path.clone(),
                        path,
                        root,
                        mtime,
                        size,
                    });
                }
            }
        }
    }
}

fn file_list(s: &KbSettings) -> Arc<Vec<FileEntry>> {
    let key = format!("{:?}|{:?}", s.roots, s.exclude);
    let mut g = LIST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = g.as_ref() {
        if l.key == key && l.at.elapsed() < LIST_TTL {
            return l.files.clone();
        }
    }
    let list = mounts::list();
    let mut files = Vec::new();
    for (i, r) in s.roots.iter().enumerate() {
        if !mounts::is_network_path(&list, r) {
            walk(r, i, &s.exclude, &mut files, 0);
            continue;
        }
        // 网络盘：连着的话先同步（第一次没有缓存时等同步完，之后在后台同步），然后读本机缓存
        let mirror = mirror_dir(r);
        if mounts::is_available(&list, r) {
            ensure_synced(r, &s.exclude, !has_files(&mirror));
        }
        let mut cached = Vec::new();
        walk(&mirror, i, &[], &mut cached, 0);
        for mut e in cached {
            let Ok(rel) = e.path.strip_prefix(&mirror) else { continue };
            let orig = r.join(rel);
            // 排除规则按原来的路径算（缓存里可能还留着刚排除的文件）
            let name = orig.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if s.exclude.iter().any(|x| x.contains('/') && excluded(&name, &orig, std::slice::from_ref(x))) {
                continue;
            }
            e.path = orig;
            files.push(e);
        }
    }
    let files = Arc::new(files);
    *g = Some(FileList {
        key,
        at: Instant::now(),
        files: files.clone(),
    });
    files
}

fn secs(t: std::io::Result<SystemTime>) -> u64 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ───────────────────────── 网络盘的本机缓存 ─────────────────────────

/// 稳定的字符串哈希（FNV-1a），用来给缓存目录起名
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// 网络盘上的知识库在本机的缓存目录：~/Library/Caches/raycast-cn/kb-mirror/<目录名>-<哈希>
pub fn mirror_dir(root: &Path) -> PathBuf {
    let name: String = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "root".into())
        .chars()
        .filter(|c| !matches!(c, '/' | ':'))
        .take(40)
        .collect();
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("raycast-cn")
        .join("kb-mirror")
        .join(format!("{name}-{:012x}", fnv(&root.to_string_lossy()) & 0xffff_ffff_ffff))
}

fn has_files(dir: &Path) -> bool {
    fs::read_dir(dir).map(|mut rd| rd.any(|e| e.is_ok())).unwrap_or(false)
}

/// 一个网络盘目录的同步情况
#[derive(Clone, Debug, Default)]
pub struct SyncState {
    pub running: bool,
    last: Option<Instant>,
    /// 上次同步完成的时间（秒）
    pub done_at: u64,
    /// 缓存里的文件数
    pub files: usize,
    /// 上次同步复制 / 删除了多少个
    pub copied: usize,
    pub removed: usize,
    pub error: Option<String>,
}

static SYNC: Mutex<Option<HashMap<PathBuf, SyncState>>> = Mutex::new(None);

fn sync_state(root: &Path) -> SyncState {
    let g = SYNC.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().and_then(|m| m.get(root).cloned()).unwrap_or_default()
}

fn update_sync(root: &Path, f: impl FnOnce(&mut SyncState)) {
    let mut g = SYNC.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new).entry(root.to_path_buf()).or_default());
}

/// 需要的话同步一次（距上次超过 SYNC_EVERY）；`wait` = 在当前线程同步完再返回（还没有缓存时）
fn ensure_synced(root: &Path, exclude: &[String], wait: bool) {
    {
        let mut g = SYNC.lock().unwrap_or_else(|e| e.into_inner());
        let st = g.get_or_insert_with(HashMap::new).entry(root.to_path_buf()).or_default();
        if st.running || st.last.is_some_and(|t| t.elapsed() < SYNC_EVERY) {
            return;
        }
        st.running = true;
        st.last = Some(Instant::now());
    }
    let root = root.to_path_buf();
    let exclude = exclude.to_vec();
    let job = move || {
        let r = sync_root(&root, &exclude);
        update_sync(&root, |st| {
            st.running = false;
            match r {
                Ok((files, copied, removed)) => {
                    st.done_at = secs(Ok(SystemTime::now()));
                    st.files = files;
                    st.copied = copied;
                    st.removed = removed;
                    st.error = None;
                }
                Err(e) => st.error = Some(e),
            }
        });
        // 让下一次检索重新读文件列表（在 file_list 里同步时它自己拿着这把锁，用 try_lock 免得死锁）
        if let Ok(mut g) = LIST.try_lock() {
            *g = None;
        }
    };
    if wait {
        job();
    } else {
        std::thread::spawn(job);
    }
}

/// 把网络盘上的 Markdown 同步到本机缓存：只复制大小或修改时间变了的文件，删掉缓存里多出来的。
/// 返回 (文件数, 复制了几个, 删除了几个)
fn sync_root(root: &Path, exclude: &[String]) -> Result<(usize, usize, usize), String> {
    let mirror = mirror_dir(root);
    fs::create_dir_all(&mirror).map_err(|e| format!("无法创建本机缓存目录：{e}"))?;
    let mut src = Vec::new();
    walk(root, 0, exclude, &mut src, 0);
    if src.is_empty() && has_files(&mirror) {
        // 可能是网络盘刚好断了：保留缓存
        return Err("网络盘上没有读到文件，先保留本机缓存".into());
    }
    let mut keep: HashSet<PathBuf> = HashSet::new();
    let mut copied = 0;
    for e in &src {
        let Ok(rel) = e.path.strip_prefix(root) else { continue };
        let dst = mirror.join(rel);
        keep.insert(dst.clone());
        let same = fs::metadata(&dst).is_ok_and(|m| m.len() == e.size && secs(m.modified()) == e.mtime);
        if same {
            continue;
        }
        if let Some(dir) = dst.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // 先写到隐藏的临时文件再改名，检索时不会读到写了一半的文件
        let tmp = dst.with_file_name(format!(".{name}.part"));
        if fs::copy(&e.path, &tmp).is_err() {
            let _ = fs::remove_file(&tmp);
            continue;
        }
        if let Ok(f) = fs::File::options().write(true).open(&tmp) {
            let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(e.mtime));
        }
        if fs::rename(&tmp, &dst).is_ok() {
            copied += 1;
        }
    }
    // 网络盘上删掉 / 排除了的文件，缓存里也删掉
    let mut cached = Vec::new();
    walk(&mirror, 0, &[], &mut cached, 0);
    let mut removed = 0;
    for e in cached {
        if !keep.contains(&e.path) && fs::remove_file(&e.path).is_ok() {
            removed += 1;
        }
    }
    // 记住它是不是 Obsidian 库（断开后也能用 obsidian:// 打开）
    let marker = mirror.join(".vault");
    if root.join(".obsidian").is_dir() {
        let _ = fs::write(&marker, b"");
    } else {
        let _ = fs::remove_file(&marker);
    }
    Ok((keep.len(), copied, removed))
}

/// 程序启动 / 改了知识库目录后，在后台先把网络盘同步一遍，第一次提问就不用等
pub fn prewarm(s: &KbSettings) {
    let s = s.clone();
    std::thread::spawn(move || {
        let list = mounts::list();
        for r in &s.roots {
            if mounts::is_network_path(&list, r) && mounts::is_available(&list, r) {
                ensure_synced(r, &s.exclude, true);
            }
        }
    });
}

/// 设置窗口里显示：每个在网络盘上的知识库目录一行
pub fn network_status(s: &KbSettings) -> Vec<String> {
    let list = mounts::list();
    let mut out = Vec::new();
    for r in &s.roots {
        if !mounts::is_network_path(&list, r) {
            continue;
        }
        let kind = mounts::mount_of(&list, r).filter(|m| m.is_network()).map(|m| m.kind_label().to_string()).unwrap_or_else(|| "网络盘".into());
        let st = sync_state(r);
        let cached = if st.files > 0 { format!("本机缓存 {} 个文件", st.files) } else if has_files(&mirror_dir(r)) { "有本机缓存".to_string() } else { "还没有本机缓存".to_string() };
        let state = if !mounts::is_available(&list, r) {
            format!("已断开 · 用{cached}检索")
        } else if st.running {
            if st.files == 0 { "正在同步到本机（第一次要复制全部文件）…".to_string() } else { "正在同步…".to_string() }
        } else if let Some(e) = &st.error {
            format!("同步失败：{e}")
        } else if st.done_at > 0 {
            let mins = secs(Ok(SystemTime::now())).saturating_sub(st.done_at) / 60;
            let when = if mins == 0 { "刚刚".to_string() } else { format!("{mins} 分钟前") };
            format!("已连接 · {cached} · {when}同步（复制 {} 个，删除 {} 个）", st.copied, st.removed)
        } else {
            format!("已连接 · {cached} · 等待同步")
        };
        out.push(format!("{kind} {} · {state}", r.display()));
    }
    out
}

// ───────────────────────── 检索 ─────────────────────────

#[derive(Clone, Debug)]
pub struct Source {
    pub path: PathBuf,
    /// 相对知识库根目录的路径
    pub rel: String,
    pub title: String,
    /// 小节标题（「一级 › 二级」）
    pub heading: String,
    pub text: String,
    pub score: f32,
    /// 文件所在的 Obsidian 库（有的话用 obsidian:// 打开）
    pub vault: Option<PathBuf>,
}

impl Source {
    pub fn label(&self) -> String {
        if self.heading.is_empty() || self.heading == self.title {
            self.title.clone()
        } else {
            format!("{} › {}", self.title, self.heading)
        }
    }

    /// obsidian://open?path=… ；不在 Obsidian 库里返回 None
    pub fn obsidian_url(&self) -> Option<String> {
        self.vault.as_ref()?;
        Some(format!("obsidian://open?path={}", crate::web::encode(&self.path.to_string_lossy())))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SearchResult {
    pub sources: Vec<Source>,
    pub files_total: usize,
    pub files_hit: usize,
    pub elapsed: Duration,
    pub terms: Vec<String>,
    /// 网络盘断开、用本机缓存检索时的说明
    pub note: Option<String>,
}

struct Scored {
    score: f32,
    file: usize,
    chunk: Chunk,
    title: String,
}

fn count(hay: &str, needle: &str) -> u32 {
    if needle.is_empty() {
        return 0;
    }
    hay.matches(needle).count() as u32
}

fn is_nav_page(path: &Path, title: &str) -> bool {
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    name.starts_with('_') || name.contains("MOC") || ["导航", "索引", "目录", "总览"].iter().any(|k| name.contains(k) || title.contains(k))
}

/// 给一个文件的每一段打分，结果追加到 out
#[allow(clippy::too_many_arguments)]
fn score_file(text: &str, fi: usize, path: &Path, rel: &str, terms: &Terms, idf: &[f32], idf_sum: f32, out: &mut Vec<Scored>) {
    let nterm = terms.terms.len().max(1);
    let (meta, body_at) = parse_frontmatter(text);
    let body = &text[body_at.min(text.len())..];
    let stem = path.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let chunks = chunk_markdown(body);
    let title = if !meta.title.is_empty() {
        meta.title.clone()
    } else {
        chunks
            .iter()
            .find_map(|c| c.heading.split(" › ").next().filter(|h| !h.is_empty()).map(String::from))
            .filter(|h| h.chars().count() <= 60)
            .unwrap_or_else(|| stem.clone())
    };
    let doc_text = format!("{} {} {} {} {}", title, stem, meta.tags.join(" "), meta.aliases.join(" "), rel).to_lowercase();
    let nav = is_nav_page(path, &title);

    for (ci, c) in chunks.into_iter().enumerate() {
        let lower = c.text.to_lowercase();
        let head = c.heading.to_lowercase();
        let len = lower.chars().count() as f32;
        let mut score = 0.0f32;
        let mut matched = 0.0f32;
        let mut text_hit = false;
        for (k, t) in terms.terms.iter().enumerate() {
            let tf = count(&lower, t) as f32;
            let in_doc = doc_text.contains(t.as_str());
            let in_head = head.contains(t.as_str());
            if tf > 0.0 || in_doc || in_head {
                matched += idf[k];
            }
            if tf > 0.0 {
                text_hit = true;
                score += idf[k] * tf * (BM25_K1 + 1.0) / (tf + BM25_K1 * (1.0 - BM25_B + BM25_B * len / AVG_CHUNK));
            }
            if in_head {
                text_hit = true;
                score += idf[k] * 1.2;
            }
            if in_doc {
                score += idf[k] * 0.8;
            }
        }
        // 只是文件名匹配、正文和小节标题都没有关键词的段，只保留文件的第一段
        if score <= 0.0 || (!text_hit && ci > 0) {
            continue;
        }
        for p in &terms.phrases {
            let n = count(&lower, p).min(3) as f32 + if head.contains(p.as_str()) || doc_text.contains(p.as_str()) { 1.0 } else { 0.0 };
            score += n * idf_sum / nterm as f32 * 1.5;
        }
        // 覆盖了多少检索词：都覆盖的段比只反复出现一个词的段更相关
        let coverage = (matched / idf_sum).clamp(0.0, 1.0);
        score *= 0.25 + 0.75 * coverage.powf(1.5);
        if nav {
            score *= 0.4;
        }
        // 太短的段信息少
        if len < 60.0 {
            score *= 0.6;
        }
        out.push(Scored {
            score,
            file: fi,
            chunk: c,
            title: title.clone(),
        });
    }
}

/// 检索：返回最相关的几段
pub fn search(s: &KbSettings, query: &str) -> Result<SearchResult, String> {
    let start = Instant::now();
    if !s.is_configured() {
        return Err("还没有设置知识库目录：设置 →「知识库」里添加".into());
    }
    // 网络盘上的目录不做 stat（断线时可能卡住），看挂载表和本机缓存
    let list = mounts::list();
    let mut offline: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for r in &s.roots {
        if mounts::is_network_path(&list, r) {
            if !mounts::is_available(&list, r) {
                if has_files(&mirror_dir(r)) {
                    offline.push(r.display().to_string());
                } else {
                    missing.push(format!("{}（网络盘已断开，也没有本机缓存）", r.display()));
                }
            }
        } else if !r.is_dir() {
            missing.push(r.display().to_string());
        }
    }
    if missing.len() == s.roots.len() {
        return Err(format!("知识库目录不存在：{}", missing.join("、")));
    }
    let note = (!offline.is_empty()).then(|| format!("网络盘已断开，用本机缓存检索：{}", offline.join("、")));
    let terms = query_terms(query);
    if terms.terms.is_empty() {
        return Ok(SearchResult {
            elapsed: start.elapsed(),
            note,
            ..Default::default()
        });
    }
    let files = file_list(s);
    let nterm = terms.terms.len();

    // 第一遍：并行读文件，找出包含检索词的文件，同时统计每个词出现在多少个文件里（算 IDF）
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 12);
    let next = AtomicUsize::new(0);
    let df: Vec<AtomicUsize> = (0..nterm).map(|_| AtomicUsize::new(0)).collect();
    let hits: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(f) = files.get(i) else { break };
                let Ok(bytes) = fs::read(&f.read) else { continue };
                let mut text = String::from_utf8_lossy(&bytes).into_owned();
                text.make_ascii_lowercase();
                let mut any = false;
                for (k, t) in terms.terms.iter().enumerate() {
                    if text.contains(t.as_str()) {
                        df[k].fetch_add(1, Ordering::Relaxed);
                        any = true;
                    }
                }
                // 路径里有关键词的也算（比如目录名、文件名就是产品名）
                if !any {
                    let p = f.path.to_string_lossy().to_lowercase();
                    any = terms.terms.iter().any(|t| p.contains(t.as_str()));
                }
                if any {
                    if let Ok(mut h) = hits.lock() {
                        h.push(i);
                    }
                }
            });
        }
    });
    let hits = hits.into_inner().unwrap_or_default();
    let n_files = files.len().max(1) as f32;
    let idf: Vec<f32> = df
        .iter()
        .map(|d| {
            let d = d.load(Ordering::Relaxed) as f32;
            ((n_files - d + 0.5) / (d + 0.5) + 1.0).ln().max(0.05)
        })
        .collect();
    let idf_sum: f32 = idf.iter().sum::<f32>().max(0.01);

    // 第二遍：并行重新读取命中的文件（这时已经在系统缓存里），切段打分；每个线程只保留得分最高的一些
    const KEEP: usize = 80;
    let next = AtomicUsize::new(0);
    let all: Mutex<Vec<Scored>> = Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                let mut local: Vec<Scored> = Vec::new();
                loop {
                    let j = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&fi) = hits.get(j) else { break };
                    let f = &files[fi];
                    let Ok(bytes) = fs::read(&f.read) else { continue };
                    let text = String::from_utf8_lossy(&bytes);
                    let rel = f.path.strip_prefix(&s.roots[f.root]).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                    score_file(&text, fi, &f.path, &rel, &terms, &idf, idf_sum, &mut local);
                    if local.len() > KEEP * 4 {
                        local.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(CmpOrdering::Equal));
                        local.truncate(KEEP);
                    }
                }
                local.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(CmpOrdering::Equal));
                local.truncate(KEEP);
                if let Ok(mut a) = all.lock() {
                    a.extend(local);
                }
            });
        }
    });
    let mut scored = all.into_inner().unwrap_or_default();

    scored.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(CmpOrdering::Equal));
    let mut per_file: HashMap<usize, usize> = HashMap::new();
    let mut seen_text: HashSet<String> = HashSet::new();
    let mut total = 0usize;
    let mut sources = Vec::new();
    for sc in scored {
        if sources.len() >= s.top_k {
            break;
        }
        let n = per_file.entry(sc.file).or_insert(0);
        if *n >= s.per_file {
            continue;
        }
        let mut text: String = sc.chunk.text.chars().take(1500).collect();
        if !seen_text.insert(text.chars().take(200).collect()) {
            continue;
        }
        let left = s.max_chars.saturating_sub(total);
        if left < 200 {
            break;
        }
        if text.chars().count() > left {
            text = text.chars().take(left).collect();
            text.push('…');
        }
        total += text.chars().count();
        *n += 1;
        let f = &files[sc.file];
        let root = &s.roots[f.root];
        let is_vault = if f.read != f.path { mirror_dir(root).join(".vault").exists() } else { root.join(".obsidian").is_dir() };
        let vault = if is_vault { Some(root.clone()) } else { None };
        sources.push(Source {
            rel: f.path.strip_prefix(root).map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
            path: f.path.clone(),
            title: sc.title,
            heading: sc.chunk.heading,
            text,
            score: sc.score,
            vault,
        });
    }
    Ok(SearchResult {
        sources,
        files_total: files.len(),
        files_hit: hits.len(),
        elapsed: start.elapsed(),
        terms: terms.terms,
        note,
    })
}

/// 追加到系统提示词里的说明
pub const SYSTEM_NOTE: &str = "回答时优先依据用户本地知识库里检索到的资料。引用资料时在句末用 [1] [2] 这样的编号标出来源；\
多段资料说法不一致时指出差异。资料里没有的内容，请明确说「知识库里没有找到相关内容」，再根据你自己的知识补充，并说明这部分不是来自知识库。";

/// 把检索到的资料和问题拼成发给大模型的内容
pub fn build_prompt(question: &str, sources: &[Source]) -> String {
    if sources.is_empty() {
        return format!("（在我的本地知识库里没有检索到相关资料。）\n\n问题：{question}");
    }
    let mut s = String::from("以下是从我的本地知识库中检索到的资料片段，按相关度排序：\n\n");
    for (i, src) in sources.iter().enumerate() {
        s.push_str(&format!("[{}] 《{}》\n来源：{}\n{}\n\n", i + 1, src.label(), src.rel, src.text.trim()));
    }
    s.push_str(&format!("---\n\n请根据以上资料回答问题，并用 [编号] 标注引用。\n\n问题：{question}"));
    s
}

// ───────────────────────── 后台检索（「kbs 关键词」） ─────────────────────────

#[derive(Default)]
struct Store {
    key: String,
    result: Option<Result<SearchResult, String>>,
}

pub struct KbSearcher {
    gen: Arc<AtomicU64>,
    store: Arc<Mutex<Store>>,
    version: Arc<AtomicU64>,
    last_key: String,
}

impl KbSearcher {
    pub fn new() -> Self {
        Self {
            gen: Arc::new(AtomicU64::new(0)),
            store: Arc::new(Mutex::new(Store::default())),
            version: Arc::new(AtomicU64::new(0)),
            last_key: String::new(),
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn invalidate(&mut self) {
        self.last_key.clear();
    }

    /// 停止输入 250ms 后在后台检索
    pub fn search(&mut self, settings: &KbSettings, q: &str, ctx: &egui::Context) {
        let key = format!("{q}\u{1}{settings:?}");
        if key == self.last_key {
            return;
        }
        self.last_key = key.clone();
        let my = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let gen = self.gen.clone();
        let store = self.store.clone();
        let version = self.version.clone();
        let settings = settings.clone();
        let q = q.to_string();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            if gen.load(Ordering::SeqCst) != my {
                return;
            }
            let r = search(&settings, &q);
            if gen.load(Ordering::SeqCst) != my {
                return;
            }
            if let Ok(mut s) = store.lock() {
                s.key = key;
                s.result = Some(r);
            }
            version.fetch_add(1, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    /// None = 还在检索
    pub fn result_for(&self, settings: &KbSettings, q: &str) -> Option<Result<SearchResult, String>> {
        let key = format!("{q}\u{1}{settings:?}");
        let s = self.store.lock().ok()?;
        if s.key == key {
            s.result.clone()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_from_questions() {
        let t = query_terms("怎么配置PaloAlto防火墙的安全策略？");
        assert!(t.terms.contains(&"paloalto".to_string()));
        assert!(t.terms.contains(&"防火".to_string()));
        assert!(t.terms.contains(&"火墙".to_string()));
        assert!(t.terms.contains(&"策略".to_string()));
        assert!(!t.terms.iter().any(|x| x.contains('怎') || x.contains('的')));
        assert!(t.phrases.contains(&"防火墙".to_string()));
        let e = query_terms("how to install cwpp5.0 agent");
        assert_eq!(e.terms, vec!["install", "cwpp5.0", "agent"]);
    }

    #[test]
    fn frontmatter() {
        let text = "---\ntitle: 青藤 HIDS 部署\ntags: [青藤云安全, 部署]\naliases:\n  - HIDS 安装\n---\n# 一级\n正文";
        let (m, at) = parse_frontmatter(text);
        assert_eq!(m.title, "青藤 HIDS 部署");
        assert_eq!(m.tags, vec!["青藤云安全", "部署"]);
        assert_eq!(m.aliases, vec!["HIDS 安装"]);
        assert!(text[at..].starts_with("# 一级"));
        assert_eq!(parse_frontmatter("没有 frontmatter").1, 0);
    }

    #[test]
    fn cleaning_and_chunks() {
        assert_eq!(clean_line("见 [[部署指南|部署]] 和 [[FAQ#安装]] ![[a.png]] ![x](b.png) 结束"), "见 部署 和 FAQ   结束");
        let md = "# 安装\n第一步，下载安装包并解压到目标目录。\n\n## 配置\n```bash\n# 这不是标题\nrun\n```\n修改配置文件里的端口号，然后重启服务。\n";
        let c = chunk_markdown(md);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].heading, "安装");
        assert_eq!(c[1].heading, "安装 › 配置");
        assert!(c[1].text.contains("# 这不是标题"));
    }

    #[test]
    fn prompt() {
        let src = Source {
            path: "/k/a.md".into(),
            rel: "a.md".into(),
            title: "A".into(),
            heading: "B".into(),
            text: "内容".into(),
            score: 1.0,
            vault: Some("/k".into()),
        };
        let p = build_prompt("问题？", &[src.clone()]);
        assert!(p.contains("[1] 《A › B》"));
        assert!(p.ends_with("问题：问题？"));
        assert!(src.obsidian_url().unwrap().starts_with("obsidian://open?path=%2Fk%2Fa.md"));
    }

    #[test]
    fn end_to_end_search() {
        let dir = std::env::temp_dir().join(format!("raycn-kb-test-{}", std::process::id()));
        let _ = fs::create_dir_all(dir.join("产品"));
        fs::write(
            dir.join("产品").join("防火墙.md"),
            "---\ntags: [PaloAlto]\n---\n# 安全策略\n在 Policies 里新建安全策略，选择源区域和目的区域，然后提交。\n# 其他\n无关内容，介绍公司历史。\n",
        )
        .unwrap();
        fs::write(dir.join("杂记.md"), "# 杂记\n今天天气很好，适合出去走走。\n").unwrap();
        let s = KbSettings {
            roots: vec![dir.clone()],
            exclude: vec![],
            top_k: 3,
            max_chars: 4000,
            per_file: 2,
        };
        let r = search(&s, "防火墙怎么配置安全策略").unwrap();
        assert!(!r.sources.is_empty());
        assert_eq!(r.sources[0].heading, "安全策略");
        assert_eq!(r.files_hit, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mirror_sync() {
        let dir = std::env::temp_dir().join(format!("raycn-kb-mirror-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("子目录")).unwrap();
        fs::write(dir.join("a.md"), "# A\n第一篇").unwrap();
        fs::write(dir.join("子目录").join("b.md"), "# B\n第二篇").unwrap();
        let mirror = mirror_dir(&dir);
        let _ = fs::remove_dir_all(&mirror);

        assert_eq!(sync_root(&dir, &[]).unwrap(), (2, 2, 0));
        assert!(mirror.join("子目录").join("b.md").is_file());
        // 没变的文件不再复制
        assert_eq!(sync_root(&dir, &[]).unwrap(), (2, 0, 0));
        // 删掉一个、改一个
        fs::remove_file(dir.join("a.md")).unwrap();
        fs::write(dir.join("子目录").join("b.md"), "# B\n第二篇，改过了，长度也变了").unwrap();
        assert_eq!(sync_root(&dir, &[]).unwrap(), (1, 1, 1));
        assert!(!mirror.join("a.md").exists());
        assert!(fs::read_to_string(mirror.join("子目录").join("b.md")).unwrap().contains("改过了"));
        assert_eq!(fnv("abc"), fnv("abc"));
        assert_ne!(mirror_dir(Path::new("/Volumes/A/知识库")), mirror_dir(Path::new("/Volumes/B/知识库")));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&mirror);
    }
}
