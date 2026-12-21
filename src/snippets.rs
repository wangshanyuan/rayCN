//! 文本片段（Snippets）
//!
//! - 保存在 ~/Library/Application Support/raycast-cn/snippets.json，用任意编辑器修改，保存后自动生效
//! - 在 RayCN 中直接搜索名称 / 关键词，或输入 `sn 关键词`；回车插入到前一个应用，Cmd+回车 仅复制
//! - 自动展开：在任意应用里输入关键词（如 `;mail`）自动替换为片段内容
//! - 占位符：{date} {time} {datetime} {weekday} {year} {month} {day} {hour} {minute} {second}
//!   {timestamp} {date+1} {date-7}（前后 N 天） {date:%Y年%m月%d日}（自定义格式）
//!   {clipboard}（当前剪贴板） {uuid} {cursor}（插入后光标停在这里）

use std::fmt::Write as _;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Datelike, Local};
use serde::{Deserialize, Serialize};

use crate::config::data_dir;
use crate::{keytap, platform};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SnippetText {
    One(String),
    /// 多行内容可以写成数组，每个元素一行（比在 JSON 里写 \n 方便）
    Lines(Vec<String>),
}

impl SnippetText {
    pub fn joined(&self) -> String {
        match self {
            SnippetText::One(s) => s.clone(),
            SnippetText::Lines(v) => v.join("\n"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    /// 自动展开关键词，建议以 ; 开头，例如 ";mail"。留空 = 不自动展开
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub keyword: String,
    pub text: SnippetText,
}

pub fn path() -> PathBuf {
    data_dir().join("snippets.json")
}

fn file_mtime() -> Option<SystemTime> {
    fs::metadata(path()).and_then(|m| m.modified()).ok()
}

pub struct SnippetStore {
    pub list: Vec<Snippet>,
    /// 文件格式错误时的提示（此时保留上一次成功读取的内容）
    pub error: Option<String>,
    mtime: Option<SystemTime>,
}

impl SnippetStore {
    pub fn load() -> Self {
        let mut s = Self {
            list: Vec::new(),
            error: None,
            mtime: None,
        };
        if !path().exists() {
            s.list = examples();
            s.save();
        }
        s.reload();
        s
    }

    fn reload(&mut self) {
        self.mtime = file_mtime();
        match fs::read_to_string(path()) {
            Ok(text) => match serde_json::from_str::<Vec<Snippet>>(&text) {
                Ok(list) => {
                    self.list = list;
                    self.error = None;
                }
                Err(e) => self.error = Some(format!("snippets.json 第 {} 行格式有误：{e}", e.line())),
            },
            Err(e) => self.error = Some(format!("无法读取 snippets.json：{e}")),
        }
    }

    /// 文件被修改过就重新读取，返回是否有变化
    pub fn reload_if_changed(&mut self) -> bool {
        if file_mtime() != self.mtime {
            self.reload();
            true
        } else {
            false
        }
    }

    fn save(&mut self) {
        let _ = fs::create_dir_all(data_dir());
        if let Ok(text) = serde_json::to_string_pretty(&self.list) {
            let _ = fs::write(path(), text);
        }
        self.mtime = file_mtime();
    }

    /// 用设置界面里编辑好的列表整体替换
    pub fn replace(&mut self, list: Vec<Snippet>) -> Result<(), String> {
        fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
        fs::write(path(), text).map_err(|e| format!("保存片段失败：{e}"))?;
        self.list = list;
        self.error = None;
        self.mtime = file_mtime();
        Ok(())
    }

    pub fn add(&mut self, name: &str, keyword: &str, text: String) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(format!("请先修复片段文件：{e}"));
        }
        let name = name.trim();
        if name.is_empty() {
            return Err("片段名称不能为空".into());
        }
        if self.list.iter().any(|s| s.name == name) {
            return Err(format!("已经有名为「{name}」的片段"));
        }
        let text = if text.contains('\n') {
            SnippetText::Lines(text.split('\n').map(String::from).collect())
        } else {
            SnippetText::One(text)
        };
        self.list.push(Snippet {
            name: name.to_string(),
            keyword: keyword.trim().to_string(),
            text,
        });
        self.save();
        Ok(())
    }

    /// 自动展开用的 (关键词, 内容模板)，关键词至少 2 个字符
    pub fn keywords(&self) -> Vec<(String, String)> {
        self.list
            .iter()
            .filter(|s| s.keyword.trim().chars().count() >= 2)
            .map(|s| (s.keyword.trim().to_string(), s.text.joined()))
            .collect()
    }
}

fn example(name: &str, keyword: &str, lines: &[&str]) -> Snippet {
    let text = if lines.len() == 1 {
        SnippetText::One(lines[0].to_string())
    } else {
        SnippetText::Lines(lines.iter().map(|s| s.to_string()).collect())
    };
    Snippet {
        name: name.into(),
        keyword: keyword.into(),
        text,
    }
}

/// 第一次运行时生成的示例片段
fn examples() -> Vec<Snippet> {
    vec![
        example("今天日期", ";date", &["{date}"]),
        example("当前日期时间", ";now", &["{datetime}"]),
        example("中文日期", ";rq", &["{date:%Y年%m月%d日} {weekday}"]),
        example("邮件模板", ";mail", &["您好，", "", "{cursor}", "", "祝好！", "{date}"]),
        example("Markdown 代码块", ";code", &["```", "{cursor}", "```"]),
        example("给剪贴板内容加书名号", ";sm", &["《{clipboard}》"]),
        example("随机 UUID", ";uuid", &["{uuid}"]),
    ]
}

// ───────────────────────── 占位符 ─────────────────────────

/// {cursor} 的临时标记（Unicode 私有区字符，正文里不会出现）
const CURSOR: char = '\u{E000}';
const WEEKDAYS: [&str; 7] = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"];

pub struct Expanded {
    pub text: String,
    /// 插入后光标需要向左移动的字符数（{cursor} 之后的字符数）
    pub cursor_back: usize,
}

/// 展开占位符；不认识的 {…} 原样保留（所以 JSON、代码里的大括号不受影响）
pub fn expand(template: &str, clipboard: Option<&str>) -> Expanded {
    expand_at(template, clipboard, Local::now())
}

fn expand_at(template: &str, clipboard: Option<&str>, now: DateTime<Local>) -> Expanded {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let replaced = after
            .find('}')
            .and_then(|end| placeholder(&after[..end], &now, clipboard).map(|v| (v, end)));
        match replaced {
            Some((v, end)) => {
                out.push_str(&v);
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);

    let cursor_back = out
        .find(CURSOR)
        .map(|pos| out[pos + CURSOR.len_utf8()..].chars().filter(|c| *c != CURSOR).count())
        .unwrap_or(0);
    let text: String = out.chars().filter(|c| *c != CURSOR).collect();
    Expanded { text, cursor_back }
}

fn fmt_time(t: &DateTime<Local>, f: &str) -> Option<String> {
    let mut s = String::new();
    // 格式写错时 chrono 返回错误，这里返回 None，占位符原样保留
    write!(s, "{}", t.format(f)).ok()?;
    Some(s)
}

fn placeholder(token: &str, now: &DateTime<Local>, clipboard: Option<&str>) -> Option<String> {
    let t = token.trim();
    match t {
        "date" => fmt_time(now, "%Y-%m-%d"),
        "time" => fmt_time(now, "%H:%M"),
        "datetime" => fmt_time(now, "%Y-%m-%d %H:%M"),
        "weekday" => Some(WEEKDAYS[now.weekday().num_days_from_monday() as usize].to_string()),
        "year" => fmt_time(now, "%Y"),
        "month" => fmt_time(now, "%m"),
        "day" => fmt_time(now, "%d"),
        "hour" => fmt_time(now, "%H"),
        "minute" => fmt_time(now, "%M"),
        "second" => fmt_time(now, "%S"),
        "timestamp" => Some(now.timestamp().to_string()),
        "clipboard" => Some(clipboard.unwrap_or("").to_string()),
        "uuid" => Some(uuid_v4()),
        "cursor" => Some(CURSOR.to_string()),
        _ => {
            if let Some(f) = t.strip_prefix("date:").or_else(|| t.strip_prefix("time:")) {
                return fmt_time(now, f);
            }
            // {date+3} {date-1}（也可以写成 {date+3d}）
            let (sign, num) = if let Some(n) = t.strip_prefix("date+") {
                (1i64, n)
            } else if let Some(n) = t.strip_prefix("date-") {
                (-1i64, n)
            } else {
                return None;
            };
            let n: i64 = num.trim().trim_end_matches('d').parse().ok()?;
            if n.abs() > 36_500 {
                return None;
            }
            let day = *now + chrono::Duration::days(sign * n);
            fmt_time(&day, "%Y-%m-%d")
        }
    }
}

fn uuid_v4() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(nanos);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

// ───────────────────────── 插入 ─────────────────────────

static RESTORE_CLIPBOARD: AtomicBool = AtomicBool::new(true);

/// 插入后是否恢复原来的剪贴板内容
pub fn set_restore_clipboard(v: bool) {
    RESTORE_CLIPBOARD.store(v, Ordering::SeqCst);
}

fn current_clipboard() -> Option<String> {
    platform::read_text()
}

/// 展开后的文本（用于「仅复制」）
pub fn expand_for_copy(template: &str) -> String {
    expand(template, current_clipboard().as_deref()).text
}

/// 先删除 `delete` 个字符，再通过剪贴板粘贴展开后的文本，最后把光标移到 {cursor}
fn insert_now(template: &str, delete: usize, delay: Duration) {
    let prev = current_clipboard();
    let ex = expand(template, prev.as_deref());
    std::thread::sleep(delay);

    for _ in 0..delete {
        keytap::post_key(keytap::KEY_DELETE, 0);
    }
    // 标记为临时内容：剪贴板历史（包括其他剪贴板工具）不会记录
    if !platform::set_clipboard_transient(&ex.text) {
        return;
    }
    std::thread::sleep(Duration::from_millis(30));
    keytap::post_key(keytap::KEY_V, keytap::FLAG_CMD);
    std::thread::sleep(Duration::from_millis(60));
    for _ in 0..ex.cursor_back {
        keytap::post_key(keytap::KEY_LEFT, 0);
    }

    if RESTORE_CLIPBOARD.load(Ordering::SeqCst) {
        if let Some(p) = prev {
            // 等目标应用读完剪贴板再恢复
            std::thread::sleep(Duration::from_millis(350));
            platform::set_clipboard_transient(&p);
        }
    }
}

/// 从 RayCN 插入：等前一个应用回到前台后粘贴
pub fn insert(template: String, delay: Duration) {
    std::thread::spawn(move || insert_now(&template, 0, delay));
}

/// 自动展开：删除刚输入的关键词（`delete` 个字符）后插入。在 RayCN 自己的输入框里不展开
pub fn auto_expand(template: String, delete: usize) {
    std::thread::spawn(move || {
        if platform::frontmost_pid() == std::process::id() as i32 {
            return;
        }
        insert_now(&template, delete, Duration::from_millis(40));
    });
}

/// 列表里显示的单行预览
pub fn preview(template: &str) -> String {
    let one: String = template.chars().take(200).collect();
    one.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 28, 9, 5, 7).unwrap()
    }

    #[test]
    fn placeholders() {
        let e = expand_at("{date} {time} {weekday}", None, at());
        assert_eq!(e.text, "2026-11-28 09:05 星期六");
        assert_eq!(expand_at("{date+3}|{date-28d}", None, at()).text, "2026-12-01|2026-10-31");
        assert_eq!(expand_at("{date:%Y年%m月%d日}", None, at()).text, "2026年11月28日");
        assert_eq!(expand_at("《{clipboard}》", Some("三体"), at()).text, "《三体》");
    }

    #[test]
    fn unknown_kept() {
        assert_eq!(expand_at(r#"{"a": 1} {foo} {"#, None, at()).text, r#"{"a": 1} {foo} {"#);
        assert_eq!(expand_at("{{date}}", None, at()).text, "{2026-11-28}");
    }

    #[test]
    fn cursor() {
        let e = expand_at("```\n{cursor}\n```", None, at());
        assert_eq!(e.text, "```\n\n```");
        assert_eq!(e.cursor_back, 4);
        assert_eq!(expand_at("abc", None, at()).cursor_back, 0);
    }

    #[test]
    fn uuid_format() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
    }

    #[test]
    fn text_forms() {
        let s: Vec<Snippet> = serde_json::from_str(
            r#"[{"name":"a","text":"x"},{"name":"b","keyword":";b","text":["1","2"]}]"#,
        )
        .unwrap();
        assert_eq!(s[0].text.joined(), "x");
        assert_eq!(s[1].text.joined(), "1\n2");
        assert!(s[0].keyword.is_empty());
    }
}
