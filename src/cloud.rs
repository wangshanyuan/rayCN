//! lazydrive 网盘：本地只留元数据的云端文件
//!
//! - 搜索：读 lazydrive 守护进程导出的 index.tsv（只有文件名、大小、时间、状态），不访问网络，守护进程没运行也能搜
//! - 打开：挂载着时直接打开挂载点下的路径（读的时候才下载）；没挂载时让守护进程下载到缓存再打开
//! - 动作：保持离线 / 取消保持离线 / 释放本地空间 / 历史版本（列出、恢复），通过控制 socket 发给守护进程
//!
//! 文件位置（和 lazydrive 一致）：`~/Library/Application Support/lazydrive/{index.tsv,ctl.sock}`，
//! 设置了环境变量 LAZYDRIVE_HOME 时是 `$LAZYDRIVE_HOME/data/`。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use serde_json::{json, Value};

use crate::file_index::{make_meta, match_tier, Meta, Query};
use crate::files::FileHit;

const HEADER: &str = "#lazydrive-index v1";
/// 历史版本列表的搜索前缀，例如 "lzv 工作/报告.docx"
pub const VERSIONS_PREFIX: &str = "lzv ";

fn data_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("LAZYDRIVE_HOME") {
        return PathBuf::from(h).join("data");
    }
    dirs::home_dir().unwrap_or_default().join("Library/Application Support/lazydrive")
}

pub fn index_path() -> PathBuf {
    data_dir().join("index.tsv")
}

pub fn socket_path() -> PathBuf {
    data_dir().join("ctl.sock")
}

#[derive(Clone, Debug)]
pub struct CloudEntry {
    /// 相对于挂载点的路径
    pub rel: String,
    /// o 仅在线，c 已下载，p 保持离线，u 待上传
    pub state: char,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: u64,
    name_lower: String,
    meta: Meta,
}

/// 一个索引来源：主云盘（`~/云盘`），或者一个托管的本地目录（每个有自己的守护进程和 index.tsv）
#[derive(Default)]
struct Source {
    /// 数据目录：index.tsv、ctl.sock 在这里
    data: PathBuf,
    main: bool,
    file_mtime: Option<SystemTime>,
    mountpoint: Option<PathBuf>,
    entries: Vec<CloudEntry>,
    by_rel: HashMap<String, usize>,
}

#[derive(Default)]
struct Loaded {
    checked: Option<Instant>,
    sources: Vec<Source>,
}

static STATE: OnceLock<RwLock<Loaded>> = OnceLock::new();

fn state() -> &'static RwLock<Loaded> {
    STATE.get_or_init(|| RwLock::new(Loaded::default()))
}

/// 主云盘的数据目录，加上每个托管目录的（`<数据目录>/folders/<id>/data`）
fn source_dirs() -> Vec<(PathBuf, bool)> {
    let main = data_dir();
    let mut out = vec![(main.clone(), true)];
    if let Ok(rd) = std::fs::read_dir(main.join("folders")) {
        let mut ds: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("data")).filter(|p| p.is_dir()).collect();
        ds.sort();
        out.extend(ds.into_iter().map(|d| (d, false)));
    }
    out
}

/// 解析 index.tsv，返回 (挂载点, 条目)
pub fn parse_index(text: &str) -> Option<(PathBuf, Vec<CloudEntry>)> {
    let mut lines = text.lines();
    let head = lines.next()?;
    let mp = head.strip_prefix(HEADER)?.trim_start_matches('\t').trim_end();
    if mp.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for line in lines {
        let mut it = line.splitn(5, '\t');
        let (Some(st), Some(dir), Some(size), Some(mtime), Some(rel)) = (it.next(), it.next(), it.next(), it.next(), it.next()) else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        let state = st.chars().next().unwrap_or('o');
        let is_dir = dir == "1";
        let size: u64 = size.parse().unwrap_or(0);
        let mtime: u64 = mtime.parse().unwrap_or(0);
        let name = rel.rsplit('/').next().unwrap_or(rel);
        out.push(CloudEntry {
            rel: rel.to_string(),
            state,
            is_dir,
            size,
            mtime,
            name_lower: name.to_lowercase(),
            meta: make_meta(name, mtime, size, is_dir),
        });
    }
    Some((PathBuf::from(mp), out))
}

/// 需要时重新读各个 index.tsv（最多每 2 秒看一次文件有没有变）
fn reload(force: bool) {
    if !force {
        if let Ok(s) = state().read() {
            if s.checked.is_some_and(|c| c.elapsed() < Duration::from_secs(2)) {
                return;
            }
        }
    }
    let dirs = source_dirs();
    let Ok(mut s) = state().write() else { return };
    s.checked = Some(Instant::now());
    let mut old = std::mem::take(&mut s.sources);
    let mut new = Vec::new();
    for (d, main) in dirs {
        let idx = d.join("index.tsv");
        // 没有 index.tsv：没装 lazydrive，或者托管目录被移除了
        let Some(mt) = std::fs::metadata(&idx).and_then(|m| m.modified()).ok() else { continue };
        let mut src = match old.iter().position(|x| x.data == d) {
            Some(k) => old.swap_remove(k),
            None => Source { data: d.clone(), main, ..Default::default() },
        };
        if force || src.file_mtime != Some(mt) {
            if let Ok(text) = std::fs::read_to_string(&idx) {
                if let Some((mp, entries)) = parse_index(&text) {
                    src.by_rel = entries.iter().enumerate().map(|(i, e)| (e.rel.clone(), i)).collect();
                    src.mountpoint = Some(mp);
                    src.entries = entries;
                    src.file_mtime = Some(mt);
                }
            }
        }
        if src.mountpoint.is_some() {
            new.push(src);
        }
    }
    // 主云盘的 index.tsv 可能是旧的（比如守护进程没在运行，挂载点后来改给了某个托管目录）：
    // 和托管目录的挂载点一样时以托管目录为准，同一个文件不出现两次
    let folder_mps: Vec<PathBuf> = new.iter().filter(|x| !x.main).filter_map(|x| x.mountpoint.clone()).collect();
    new.retain(|x| !(x.main && x.mountpoint.as_ref().is_some_and(|m| folder_mps.contains(m))));
    s.sources = new;
}

/// 马上重新读 index.tsv（测试用）
#[cfg(test)]
pub fn reload_now() {
    reload(true)
}

/// 主云盘的挂载点（没装 lazydrive 时为 None）
pub fn mountpoint() -> Option<PathBuf> {
    reload(false);
    state().read().ok()?.sources.iter().find(|s| s.main).and_then(|s| s.mountpoint.clone())
}

/// 所有挂载点：主云盘和托管目录
pub fn mountpoints() -> Vec<PathBuf> {
    reload(false);
    state().read().map(|s| s.sources.iter().filter_map(|x| x.mountpoint.clone()).collect()).unwrap_or_default()
}

/// 路径属于哪个来源：(来源下标, 相对于它挂载点的路径)。挂载点本身返回空的相对路径
fn locate(s: &Loaded, p: &Path) -> Option<(usize, String)> {
    let mut best: Option<(usize, usize)> = None;
    for (i, src) in s.sources.iter().enumerate() {
        let Some(mp) = &src.mountpoint else { continue };
        if p.starts_with(mp) {
            let n = mp.components().count();
            if best.map_or(true, |(_, m)| n > m) {
                best = Some((i, n));
            }
        }
    }
    let (i, _) = best?;
    let mp = s.sources[i].mountpoint.as_ref()?;
    Some((i, p.strip_prefix(mp).ok()?.to_string_lossy().to_string()))
}

/// 路径在 lazydrive 的挂载点下面（主云盘或者托管目录）
pub fn is_cloud_path(p: &Path) -> bool {
    reload(false);
    state().read().map(|s| locate(&s, p).is_some()).unwrap_or(false)
}

/// 发给守护进程用的路径：主云盘里是相对路径（`lzv 工作/报告.docx` 这种写法也能用），
/// 托管目录里是完整路径（守护进程认得自己挂载点下的完整路径，RayCN 按它找到是哪个托管目录）
pub fn rel_of(p: &Path) -> Option<String> {
    reload(false);
    let s = state().read().ok()?;
    let (i, rel) = locate(&s, p)?;
    if rel.is_empty() {
        return None;
    }
    Some(if s.sources[i].main { rel } else { p.to_string_lossy().to_string() })
}

fn entry_of(p: &Path) -> Option<CloudEntry> {
    reload(false);
    let s = state().read().ok()?;
    let (i, rel) = locate(&s, p)?;
    let src = &s.sources[i];
    src.by_rel.get(&rel).and_then(|k| src.entries.get(*k)).cloned()
}

/// 云端文件的状态：o 仅在线，c 已下载，p 保持离线，u 待上传
pub fn state_of(p: &Path) -> Option<char> {
    entry_of(p).map(|e| e.state)
}

pub fn is_dir(p: &Path) -> bool {
    entry_of(p).is_some_and(|e| e.is_dir)
}

pub fn state_label(c: char) -> &'static str {
    match c {
        'c' => "💾 已下载",
        'p' => "📌 保持离线",
        'u' => "⬆️ 待上传",
        _ => "☁️ 仅在线",
    }
}

/// 按文件名搜索（和本机文件索引一样的规则：多关键词、拼音、扩展名、#类型）
pub fn search(q: &Query, limit: usize) -> (Vec<FileHit>, bool) {
    let mut hits = Vec::new();
    if q.is_empty() {
        return (hits, false);
    }
    reload(false);
    let Ok(s) = state().read() else { return (hits, false) };
    let joined = q.words.join(" ");
    let mut truncated = false;
    'outer: for src in &s.sources {
        let Some(mp) = &src.mountpoint else { continue };
        // 托管目录按完整路径匹配关键词（文件夹名本身也算，比如搜"南洋 报告"）
        let base = if src.main { String::new() } else { mp.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() };
        for e in &src.entries {
            if !q.accepts(&e.name_lower, e.is_dir) {
                continue;
            }
            let full;
            let rel_for_match = if base.is_empty() {
                e.rel.as_str()
            } else {
                full = format!("{base}/{}", e.rel);
                full.as_str()
            };
            let Some(tier) = match_tier(&q.words, &joined, rel_for_match, &e.meta) else { continue };
            hits.push(FileHit { path: mp.join(&e.rel), mtime: e.mtime, size: e.size, is_dir: e.is_dir, tier });
            if hits.len() >= limit {
                truncated = true;
                break 'outer;
            }
        }
    }
    (hits, truncated)
}

/// 主云盘的挂载点现在挂着
pub fn is_mounted() -> bool {
    let Some(mp) = mountpoint() else { return false };
    crate::mounts::list().iter().any(|m| m.path == mp && m.fstype == "nfs")
}

/// 这个路径所在的挂载点（主云盘或托管目录）现在挂着
pub fn is_mounted_at(p: &Path) -> bool {
    reload(false);
    let mp = {
        let Ok(s) = state().read() else { return false };
        match locate(&s, p) {
            Some((i, _)) => s.sources[i].mountpoint.clone(),
            None => None,
        }
    };
    let Some(mp) = mp else { return false };
    crate::mounts::list().iter().any(|m| m.path == mp && m.fstype == "nfs")
}

/// 管这个路径的守护进程的控制 socket：完整路径按挂载点找托管目录，相对路径是主云盘
pub fn socket_for(key: &str) -> PathBuf {
    if key.starts_with('/') {
        reload(false);
        if let Ok(s) = state().read() {
            if let Some((i, _)) = locate(&s, Path::new(key)) {
                return s.sources[i].data.join("ctl.sock");
            }
        }
    }
    socket_path()
}

/// 给主云盘的守护进程发一个请求
pub fn call(req: Value, timeout: Duration) -> Result<Value, String> {
    call_at(&socket_path(), req, timeout)
}

/// 给管 key 这个路径的守护进程发请求（托管目录有各自的守护进程）
pub fn call_for(key: &str, req: Value, timeout: Duration) -> Result<Value, String> {
    call_at(&socket_for(key), req, timeout)
}

fn call_at(sock: &Path, req: Value, timeout: Duration) -> Result<Value, String> {
    let mut s = UnixStream::connect(sock).map_err(|e| format!("lazydrive 守护进程没有运行（{e}）"))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
    let mut line = req.to_string();
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(|e| format!("发送请求失败：{e}"))?;
    let mut reader = BufReader::new(s);
    let mut resp = String::new();
    reader.read_line(&mut resp).map_err(|e| format!("等待回复失败：{e}"))?;
    let v: Value = serde_json::from_str(resp.trim()).map_err(|e| format!("回复格式错误：{e}"))?;
    if v["ok"].as_bool() == Some(true) {
        Ok(v["data"].clone())
    } else {
        Err(v["error"].as_str().unwrap_or("未知错误").to_string())
    }
}

/// 打开云端文件：挂载着时直接打开（系统读文件时按需下载）；
/// 没挂载时在后台让守护进程下载到缓存再打开（保存后守护进程会自动上传）
pub fn open_in_background(p: PathBuf, reveal: bool) {
    if is_mounted_at(&p) {
        if reveal {
            crate::platform::reveal(&p)
        } else {
            crate::platform::open_path(&p)
        }
        return;
    }
    let Some(rel) = rel_of(&p) else {
        crate::platform::open_path(&p);
        return;
    };
    std::thread::spawn(move || match call_for(&rel, json!({"cmd": "open", "path": rel}), Duration::from_secs(3600)) {
        Ok(v) => match v["local_path"].as_str() {
            Some(local) => {
                let local = PathBuf::from(local);
                if reveal {
                    crate::platform::reveal(&local)
                } else {
                    crate::platform::open_path(&local)
                }
            }
            None => crate::platform::notify("RayCN", "lazydrive 没有返回文件路径"),
        },
        Err(e) => crate::platform::notify("RayCN", &format!("打开失败：{e}")),
    });
}

/// 对云端文件的操作
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Pin(String),
    Unpin(String),
    Evict(String),
    Restore { rel: String, version: String, as_copy: bool },
}

impl Op {
    /// Cmd+回车：恢复成副本
    pub fn alt(&self) -> Op {
        match self {
            Op::Restore { rel, version, .. } => Op::Restore { rel: rel.clone(), version: version.clone(), as_copy: true },
            other => other.clone(),
        }
    }

    /// 操作的是哪个路径（用来找到管它的守护进程）
    pub fn path(&self) -> &str {
        match self {
            Op::Pin(p) | Op::Unpin(p) | Op::Evict(p) => p,
            Op::Restore { rel, .. } => rel,
        }
    }

    pub fn request(&self) -> Value {
        match self {
            Op::Pin(p) => json!({"cmd": "pin", "path": p}),
            Op::Unpin(p) => json!({"cmd": "unpin", "path": p}),
            Op::Evict(p) => json!({"cmd": "evict", "path": p}),
            Op::Restore { rel, version, as_copy } => json!({"cmd": "restore", "path": rel, "version": version, "as_copy": as_copy}),
        }
    }

    fn done_message(&self, data: &Value) -> String {
        match self {
            Op::Pin(p) => format!("已设为保持离线：{p}"),
            Op::Unpin(p) => format!("已取消保持离线：{p}"),
            Op::Evict(p) => {
                let mb = data["freed"].as_f64().unwrap_or(0.0) / 1024.0 / 1024.0;
                let skipped = data["skipped_dirty"].as_i64().unwrap_or(0);
                if skipped > 0 {
                    format!("已释放 {mb:.1} MB：{p}（{skipped} 个文件还没上传完，暂时保留）")
                } else {
                    format!("已释放 {mb:.1} MB 本地空间：{p}")
                }
            }
            Op::Restore { .. } => format!("已恢复：{}", data["restored"].as_str().unwrap_or("")),
        }
    }
}

/// 在后台执行，完成后发系统通知
pub fn run_op(op: Op) {
    std::thread::spawn(move || {
        match call_for(op.path(), op.request(), Duration::from_secs(3600)) {
            Ok(v) => crate::platform::notify("RayCN", &op.done_message(&v)),
            Err(e) => crate::platform::notify("RayCN", &format!("操作失败：{e}")),
        }
        reload(true);
        if let Op::Restore { rel, .. } = &op {
            if let Ok(mut m) = versions_cache().lock() {
                m.remove(rel);
            }
        }
    });
}

#[derive(Clone, Debug)]
pub struct Version {
    /// 版本文件名（恢复时用）
    pub name: String,
    pub time_text: String,
    pub size: u64,
    pub deleted: bool,
}

#[derive(Clone, Debug)]
pub enum Versions {
    Loading,
    Ready(Vec<Version>),
    Failed(String),
}

static VERSIONS: OnceLock<Mutex<HashMap<String, (Instant, Versions)>>> = OnceLock::new();
static VERSIONS_DIRTY: AtomicBool = AtomicBool::new(false);

fn versions_cache() -> &'static Mutex<HashMap<String, (Instant, Versions)>> {
    VERSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 历史版本读完了，界面需要刷新（读一次就清掉）
pub fn take_versions_dirty() -> bool {
    VERSIONS_DIRTY.swap(false, Ordering::SeqCst)
}

pub fn parse_versions(v: &Value) -> Vec<Version> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|x| Version {
                    name: x["name"].as_str().unwrap_or("").to_string(),
                    time_text: x["time_text"].as_str().unwrap_or("").to_string(),
                    size: x["size"].as_u64().unwrap_or(0),
                    deleted: x["deleted"].as_bool().unwrap_or(false),
                })
                .filter(|v| !v.name.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// 某个文件的历史版本：第一次调用时在后台读取，读完后界面会刷新
pub fn versions(rel: &str, ctx: &egui::Context) -> Versions {
    let rel = rel.trim().trim_start_matches('/').to_string();
    if let Ok(m) = versions_cache().lock() {
        if let Some((t, v)) = m.get(&rel) {
            if matches!(v, Versions::Loading) || t.elapsed() < Duration::from_secs(30) {
                return v.clone();
            }
        }
    }
    if let Ok(mut m) = versions_cache().lock() {
        m.insert(rel.clone(), (Instant::now(), Versions::Loading));
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = match call_for(&rel, json!({"cmd": "versions", "path": rel}), Duration::from_secs(60)) {
            Ok(v) => Versions::Ready(parse_versions(&v)),
            Err(e) => Versions::Failed(e),
        };
        if let Ok(mut m) = versions_cache().lock() {
            m.insert(rel, (Instant::now(), r));
        }
        VERSIONS_DIRTY.store(true, Ordering::SeqCst);
        ctx.request_repaint();
    });
    Versions::Loading
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#lazydrive-index v1\t/Users/me/云盘\n\
        o\t1\t0\t100\t工作\n\
        o\t0\t1234\t200\t工作/季度报告.docx\n\
        c\t0\t10\t300\t工作/预算.xlsx\n\
        p\t0\t5\t400\t照片/旅行.jpg\n\
        bad line\n";

    #[test]
    fn parse() {
        let (mp, es) = parse_index(SAMPLE).unwrap();
        assert_eq!(mp, PathBuf::from("/Users/me/云盘"));
        assert_eq!(es.len(), 4);
        assert!(es[0].is_dir);
        assert_eq!(es[1].rel, "工作/季度报告.docx");
        assert_eq!(es[1].size, 1234);
        assert_eq!(es[2].state, 'c');
        assert!(parse_index("随便的内容").is_none());
        assert!(parse_index("#lazydrive-index v1\t\n").is_none());
    }

    #[test]
    fn matching() {
        let (mp, es) = parse_index(SAMPLE).unwrap();
        let find = |q: &str| -> Vec<String> {
            let q = Query::parse(q);
            let joined = q.words.join(" ");
            es.iter()
                .filter(|e| q.accepts(&e.name_lower, e.is_dir))
                .filter(|e| match_tier(&q.words, &joined, &e.rel, &e.meta).is_some())
                .map(|e| mp.join(&e.rel).to_string_lossy().to_string())
                .collect()
        };
        assert_eq!(find("报告"), vec!["/Users/me/云盘/工作/季度报告.docx"]);
        assert_eq!(find("jdbg"), vec!["/Users/me/云盘/工作/季度报告.docx"], "拼音首字母");
        assert_eq!(find(".xlsx"), vec!["/Users/me/云盘/工作/预算.xlsx"]);
        assert_eq!(find("#图片"), vec!["/Users/me/云盘/照片/旅行.jpg"]);
        assert_eq!(find("工作 预算"), vec!["/Users/me/云盘/工作/预算.xlsx"], "关键词分布在文件夹和文件名里");
    }

    #[test]
    fn several_sources() {
        let tmp = std::env::temp_dir().join(format!("raycn-cloud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let main = tmp.join("data");
        let f1 = main.join("folders/aaa/data");
        let f2 = main.join("folders/bbb/data");
        for d in [&main, &f1, &f2] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(main.join("index.tsv"), "#lazydrive-index v1\t/Users/me/云盘\no\t0\t10\t1\t工作/年度报告.docx\n").unwrap();
        std::fs::write(f1.join("index.tsv"), "#lazydrive-index v1\t/V/桌面/南洋商业银行巡检\no\t0\t20\t2\t第三季度巡检报告.docx\no\t1\t0\t2\t子目录\nc\t0\t5\t2\t子目录/截图.docx\n").unwrap();
        std::fs::write(f2.join("index.tsv"), "#lazydrive-index v1\t/V/桌面/交银国际信托\no\t0\t30\t3\t巡检报告.pdf\n").unwrap();
        std::env::set_var("LAZYDRIVE_HOME", &tmp);
        reload(true);
        let mut mps = mountpoints();
        mps.sort();
        assert_eq!(mps.len(), 3, "{mps:?}");
        assert_eq!(mountpoint(), Some(PathBuf::from("/Users/me/云盘")), "mountpoint() 还是主云盘的");
        let names = |q: &str| -> Vec<String> {
            let mut v: Vec<String> = search(&Query::parse(q), 100).0.into_iter().map(|h| h.path.to_string_lossy().to_string()).collect();
            v.sort();
            v
        };
        assert_eq!(names("报告"), vec!["/Users/me/云盘/工作/年度报告.docx", "/V/桌面/交银国际信托/巡检报告.pdf", "/V/桌面/南洋商业银行巡检/第三季度巡检报告.docx"]);
        assert_eq!(names("南洋 截图"), vec!["/V/桌面/南洋商业银行巡检/子目录/截图.docx"], "托管目录的文件夹名也参与匹配");
        // 只有一个关键词时要在文件名里（和 RayCN 原来的规则一样）；两个以上时其余的可以在文件夹名里
        assert!(names("交银 .pdf").is_empty(), "文件名里没有交银");
        assert_eq!(names("交银 巡检 .pdf"), vec!["/V/桌面/交银国际信托/巡检报告.pdf"]);
        let p = Path::new("/V/桌面/南洋商业银行巡检/子目录/截图.docx");
        assert!(is_cloud_path(p) && is_cloud_path(Path::new("/V/桌面/交银国际信托")));
        assert!(!is_cloud_path(Path::new("/V/桌面/别的/x.docx")));
        assert_eq!(state_of(p), Some('c'));
        assert!(is_dir(Path::new("/V/桌面/南洋商业银行巡检/子目录")));
        assert_eq!(rel_of(p).as_deref(), Some("/V/桌面/南洋商业银行巡检/子目录/截图.docx"), "托管目录用完整路径");
        assert_eq!(rel_of(Path::new("/Users/me/云盘/工作/年度报告.docx")).as_deref(), Some("工作/年度报告.docx"), "主云盘用相对路径");
        assert_eq!(rel_of(Path::new("/V/桌面/交银国际信托")), None, "挂载点本身没有相对路径");
        assert_eq!(socket_for("/V/桌面/交银国际信托/巡检报告.pdf"), f2.join("ctl.sock"));
        assert_eq!(socket_for("/V/桌面/南洋商业银行巡检/子目录/截图.docx"), f1.join("ctl.sock"));
        assert_eq!(socket_for("工作/年度报告.docx"), main.join("ctl.sock"));
        assert_eq!(socket_for("/Users/me/云盘/工作/年度报告.docx"), main.join("ctl.sock"));
        assert_eq!(Op::Evict("/V/桌面/交银国际信托/巡检报告.pdf".into()).path(), "/V/桌面/交银国际信托/巡检报告.pdf");
        // 主云盘的旧 index.tsv 指向了某个托管目录的挂载点：以托管目录为准，不重复
        std::fs::write(main.join("index.tsv"), "#lazydrive-index v1\t/V/桌面/南洋商业银行巡检\no\t0\t20\t2\t第三季度巡检报告.docx\n").unwrap();
        reload(true);
        assert_eq!(names("第三季度"), vec!["/V/桌面/南洋商业银行巡检/第三季度巡检报告.docx"], "不出现两次");
        assert_eq!(mountpoint(), None, "旧的主云盘索引不算");
        assert_eq!(socket_for("/V/桌面/南洋商业银行巡检/第三季度巡检报告.docx"), f1.join("ctl.sock"));
        std::fs::write(main.join("index.tsv"), "#lazydrive-index v1\t/Users/me/云盘\no\t0\t10\t1\t工作/年度报告.docx\n").unwrap();
        reload(true);
        // 托管目录移除后（index.tsv 没了）就不再出现
        std::fs::remove_dir_all(main.join("folders/bbb")).unwrap();
        reload(true);
        assert_eq!(mountpoints().len(), 2);
        assert!(names("交银").is_empty());
        std::env::remove_var("LAZYDRIVE_HOME");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 连真实的托管目录：RAYCN_LIVE_FOLDERS=1 LAZYDRIVE_HOME=<lazydrive 的配置目录>
    /// cargo test --release folders_live -- --ignored --nocapture --test-threads=1
    /// 只读搜索，再对一个小文件做"保持离线 → 取消 → 释放空间"（只影响本地缓存）
    #[test]
    #[ignore]
    fn folders_live() {
        if std::env::var("RAYCN_LIVE_FOLDERS").ok().as_deref() != Some("1") {
            eprintln!("没有设置 RAYCN_LIVE_FOLDERS=1，跳过");
            return;
        }
        let mut fails = 0;
        let mut check = |ok: bool, what: &str, extra: String| {
            if ok {
                eprintln!("  ✅ {what}");
            } else {
                eprintln!("  ❌ {what} {extra}");
                fails += 1;
            }
        };
        reload(true);
        let mps = mountpoints();
        eprintln!("== 1. 挂载点（主云盘 + 托管目录）");
        for m in &mps {
            eprintln!("  {}", m.display());
        }
        let main_mp = mountpoint();
        let folders: Vec<PathBuf> = mps.iter().filter(|m| Some((*m).clone()) != main_mp).cloned().collect();
        let mut uniq = mps.clone();
        uniq.sort();
        uniq.dedup();
        check(uniq.len() == mps.len(), "没有重复的挂载点", format!("{mps:?}"));
        check(folders.len() >= 2, &format!("找到 {} 个托管目录", folders.len()), String::new());
        eprintln!("== 2. 搜索");
        for f in &folders {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            let key: String = name.chars().take(2).collect();
            let (hits, _) = search(&Query::parse(&key), 1000);
            let mine: Vec<&FileHit> = hits.iter().filter(|h| h.path.starts_with(f)).collect();
            check(!mine.is_empty(), &format!("搜「{key}」找到 {name} 里的 {} 项，比如 {}", mine.len(), mine.first().map(|h| h.path.strip_prefix(f).unwrap().display().to_string()).unwrap_or_default()), String::new());
            let (hits, _) = search(&Query::parse(".docx"), 1000);
            let n = hits.iter().filter(|h| h.path.starts_with(f) && !h.is_dir).count();
            check(n > 0, &format!("搜「.docx」找到 {name} 里的 {n} 个文件"), String::new());
            check(is_mounted_at(f), &format!("{name} 挂着"), String::new());
        }
        eprintln!("== 3. 每个托管目录的守护进程");
        for f in &folders {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            let key = f.join("x").to_string_lossy().to_string();
            match call_for(&key, json!({"cmd": "status"}), Duration::from_secs(10)) {
                Ok(v) => check(v["mountpoint"].as_str() == Some(&*f.to_string_lossy()), &format!("{name}：找到了它自己的守护进程（{}）", socket_for(&key).display()), format!("{v}")),
                Err(e) => check(false, &format!("{name}：连守护进程"), e),
            }
        }
        eprintln!("== 4. 状态和 Cmd+K 操作（{} 里最小的文件）", folders.last().unwrap().display());
        let f = folders.last().unwrap().clone();
        let (hits, _) = search(&Query::parse(".docx"), 1000);
        let Some(h) = hits.iter().filter(|h| h.path.starts_with(&f) && !h.is_dir).min_by_key(|h| h.size) else {
            check(false, "找一个 docx", String::new());
            panic!("没有 docx");
        };
        let p = h.path.clone();
        let rel = rel_of(&p).unwrap_or_default();
        check(rel == p.to_string_lossy(), &format!("{} → 发给守护进程的路径是完整路径", p.display()), rel.clone());
        eprintln!("  状态：{:?}", state_of(&p));
        let wait_state = |want: char| -> bool {
            for _ in 0..40 {
                reload(true);
                if state_of(&p) == Some(want) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            false
        };
        let r = call_for(&rel, Op::Pin(rel.clone()).request(), Duration::from_secs(120));
        check(r.is_ok(), "保持离线", format!("{r:?}"));
        check(wait_state('p'), "状态变成 📌 保持离线", format!("{:?}", state_of(&p)));
        let r = call_for(&rel, Op::Unpin(rel.clone()).request(), Duration::from_secs(120));
        check(r.is_ok(), "取消保持离线", format!("{r:?}"));
        let r = call_for(&rel, Op::Evict(rel.clone()).request(), Duration::from_secs(120));
        check(r.is_ok(), &format!("释放本地空间：{}", r.as_ref().map(|v| v.to_string()).unwrap_or_default()), format!("{r:?}"));
        check(wait_state('o'), "状态变回 ☁️ 仅在线", format!("{:?}", state_of(&p)));
        let r = call_for(&rel, json!({"cmd": "versions", "path": rel}), Duration::from_secs(60));
        check(r.is_ok(), &format!("历史版本：{} 个", r.as_ref().map(|v| parse_versions(v).len()).unwrap_or(0)), format!("{r:?}"));
        eprintln!("================ 结果（RayCN 搜索托管目录）：失败 {fails} 项 ================");
        assert_eq!(fails, 0);
    }

    #[test]
    fn ops() {
        let r = Op::Restore { rel: "a.txt".into(), version: "v".into(), as_copy: false };
        assert_eq!(r.alt(), Op::Restore { rel: "a.txt".into(), version: "v".into(), as_copy: true });
        assert_eq!(r.request()["cmd"], "restore");
        assert_eq!(Op::Pin("x".into()).request(), json!({"cmd": "pin", "path": "x"}));
        let vs = parse_versions(&json!([{"name": "20261215-130501-123.docx", "time_text": "2026-12-15 13:05:01", "size": 10, "deleted": false}]));
        assert_eq!(vs.len(), 1);
        assert_eq!(vs[0].size, 10);
    }
}
