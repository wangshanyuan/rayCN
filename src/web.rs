//! 网页搜索与网址识别

use crate::model::{Action, Item, Kind};

pub struct Engine {
    /// 主前缀
    pub key: &'static str,
    /// 其他可用的前缀
    pub aliases: &'static [&'static str],
    pub name: &'static str,
    pub badge: &'static str,
    pub url: &'static str,
}

/// 前缀搜索：输入 "bd 关键词" 直接用百度搜索
pub const ENGINES: &[Engine] = &[
    Engine { key: "bd", aliases: &["baidu", "百度"], name: "百度", badge: "百", url: "https://www.baidu.com/s?wd={q}" },
    Engine { key: "by", aliases: &["bing", "必应"], name: "必应", badge: "必", url: "https://cn.bing.com/search?q={q}" },
    Engine { key: "bi", aliases: &["bingi", "bing国际"], name: "Bing 国际版", badge: "B", url: "https://www.bing.com/search?q={q}&ensearch=1" },
    Engine { key: "so", aliases: &["360"], name: "360 搜索", badge: "360", url: "https://www.so.com/s?q={q}" },
    Engine { key: "gg", aliases: &["google", "谷歌"], name: "Google", badge: "G", url: "https://www.google.com/search?q={q}" },
    Engine { key: "gh", aliases: &["github"], name: "GitHub", badge: "GH", url: "https://github.com/search?q={q}&type=repositories" },
    Engine { key: "zh", aliases: &["zhihu", "知乎"], name: "知乎", badge: "知", url: "https://www.zhihu.com/search?q={q}" },
    Engine { key: "bili", aliases: &["b站"], name: "哔哩哔哩", badge: "B站", url: "https://search.bilibili.com/all?keyword={q}" },
    Engine { key: "bfy", aliases: &["必应翻译"], name: "必应翻译", badge: "译", url: "https://cn.bing.com/translator?text={q}" },
    Engine { key: "crates", aliases: &[], name: "crates.io", badge: "C", url: "https://crates.io/search?q={q}" },
    Engine { key: "rs", aliases: &["docs"], name: "docs.rs", badge: "RS", url: "https://docs.rs/releases/search?query={q}" },
];

/// 默认兜底搜索引擎（每次搜索结果末尾都会出现）
pub const DEFAULT_ENGINES: [&str; 4] = ["bd", "by", "so", "gg"];

pub fn find(key: &str) -> Option<&'static Engine> {
    ENGINES.iter().find(|e| {
        e.key.eq_ignore_ascii_case(key) || e.aliases.iter().any(|a| a.eq_ignore_ascii_case(key))
    })
}

pub fn parse_prefix(q: &str) -> Option<(&'static Engine, &str)> {
    let (key, rest) = q.split_once(' ')?;
    let engine = find(key)?;
    Some((engine, rest.trim()))
}

pub fn search_item(engine: &Engine, q: &str) -> Item {
    let url = engine.url.replace("{q}", &encode(q));
    let prefixes = std::iter::once(engine.key)
        .chain(engine.aliases.iter().copied())
        .collect::<Vec<_>>()
        .join(" / ");
    Item::new(
        format!("web:{}", engine.key),
        format!("用{}搜索 “{}”", engine.name, q),
        format!("前缀：{prefixes} + 空格 + 关键词"),
        Kind::Web,
        Action::OpenUrl(url),
    )
    .with_badge(engine.badge)
}

pub fn looks_like_url(q: &str) -> bool {
    let q = q.trim();
    if q.starts_with("http://") || q.starts_with("https://") {
        return !q.contains(char::is_whitespace);
    }
    if q.contains(char::is_whitespace) || !q.contains('.') {
        return false;
    }
    let host = q.split('/').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    let tld = host.rsplit('.').next().unwrap_or("");
    !host.starts_with('.')
        && (2..=12).contains(&tld.len())
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

pub fn normalize_url(q: &str) -> String {
    let q = q.trim();
    if q.starts_with("http://") || q.starts_with("https://") {
        q.to_string()
    } else {
        format!("https://{q}")
    }
}

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes() {
        assert_eq!(parse_prefix("bd 天气").map(|(e, q)| (e.key, q)), Some(("bd", "天气")));
        assert_eq!(parse_prefix("baidu 天气").map(|(e, _)| e.key), Some("bd"));
        assert_eq!(parse_prefix("bing rust").map(|(e, _)| e.key), Some("by"));
        assert_eq!(parse_prefix("360 新闻").map(|(e, _)| e.key), Some("so"));
        assert_eq!(parse_prefix("Google rust egui").map(|(e, q)| (e.key, q)), Some(("gg", "rust egui")));
        assert!(parse_prefix("微信 你好").is_none());
        for k in DEFAULT_ENGINES {
            assert!(find(k).is_some(), "{k}");
        }
    }

    #[test]
    fn url_encode() {
        assert_eq!(encode("a b"), "a%20b");
        assert_eq!(encode("天"), "%E5%A4%A9");
    }
}
