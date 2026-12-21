//! Emoji 搜索：数据来自 Unicode CLDR（中文 / 英文名称和关键词，约 1900 个，不含肤色变体）
//!
//! 输入 `em 关键词`（或 `emoji 关键词`、`表情 关键词`），支持中文、拼音、首字母、英文：
//! `em 笑`、`em xiao`、`em heart`、`em 猫`

use std::sync::OnceLock;

use crate::matcher::{build_keys, Matcher};

const DATA: &str = include_str!("../assets/emoji.tsv");

pub struct Emoji {
    pub ch: &'static str,
    pub name: &'static str,
    /// 中文关键词，用 | 分隔
    pub keywords: &'static str,
    pub en: &'static str,
    keys: Vec<String>,
}

impl Emoji {
    /// 列表里显示的关键词
    pub fn describe(&self) -> String {
        let kw: Vec<&str> = self.keywords.split('|').filter(|s| !s.is_empty()).take(6).collect();
        match (kw.is_empty(), self.en.is_empty()) {
            (true, true) => String::new(),
            (true, false) => self.en.to_string(),
            (false, true) => kw.join("、"),
            (false, false) => format!("{} · {}", kw.join("、"), self.en),
        }
    }
}

pub fn all() -> &'static [Emoji] {
    static ALL: OnceLock<Vec<Emoji>> = OnceLock::new();
    ALL.get_or_init(|| {
        DATA.lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let ch = parts.next()?.trim();
                if ch.is_empty() {
                    return None;
                }
                let zh = parts.next().unwrap_or("").trim();
                let keywords = parts.next().unwrap_or("").trim();
                let en = parts.next().unwrap_or("").trim();
                let en_kw = parts.next().unwrap_or("").trim();
                let name = if zh.is_empty() { en } else { zh };

                let mut names: Vec<&str> = vec![name];
                names.extend(keywords.split('|').filter(|s| !s.is_empty()).take(8));
                if !en.is_empty() && en != name {
                    names.push(en);
                }
                names.extend(en_kw.split('|').filter(|s| !s.is_empty()));
                Some(Emoji {
                    ch,
                    name,
                    keywords,
                    en,
                    keys: build_keys(&names),
                })
            })
            .collect()
    })
}

/// 显示用：去掉变体选择符 U+FE0F（egui 不认识，会显示成方框）。复制 / 粘贴仍用完整的字符
pub fn display(ch: &str) -> String {
    ch.chars().filter(|c| *c != '\u{FE0F}').collect()
}

/// 搜索，返回 (序号, 分数)，分数越高越相关
pub fn search(q: &str, matcher: &Matcher) -> Vec<(usize, i64)> {
    let q = q.trim();
    let mut hits: Vec<(usize, i64)> = all()
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if e.ch == q || display(e.ch) == q {
                return Some((i, 100_000));
            }
            matcher.score(&e.keys, q).map(|s| (i, s))
        })
        .collect();
    hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_loaded() {
        assert!(all().len() > 1500);
        assert!(all().iter().any(|e| e.name == "嘿嘿"));
    }

    #[test]
    fn search_chinese_and_pinyin() {
        let m = Matcher::new();
        let top = |q: &str| all()[search(q, &m)[0].0].ch;
        assert_eq!(top("嘿嘿"), "😀");
        assert!(search("xiao", &m).len() > 5);
        assert!(!search("heart", &m).is_empty());
        assert_eq!(display("❤️"), "❤");
    }
}
