//! 自定义：快捷链接（Quicklinks）、别名、置顶、自定义全局快捷键
//!
//! 快捷链接：常用网址、搜索模板、文件夹、应用深度链接。链接里写 `{query}`，使用时输入「关键词 空格 内容」，
//! 例如关键词 `tb` + 链接 `https://s.taobao.com/search?q={query}`，输入 `tb 机械键盘` 就直接搜淘宝。
//! 还支持 `{clipboard}` `{date}` 等占位符（和文本片段一样）。
//!
//! 别名 / 置顶 / 快捷键可以给任何结果设置（应用、命令、快捷链接、文本片段、AI 命令、文件），按结果的 id 保存：
//! - 别名：输入别名时这一项排第一
//! - 置顶：显示在首页，搜索时也更靠前
//! - 快捷键：全局快捷键；应用按一下打开、再按一下隐藏

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{platform, snippets, web};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Quicklink {
    pub name: String,
    /// 网址、文件 / 文件夹路径，或应用的深度链接（如 obsidian://、vscode://）
    pub link: String,
    /// 关键词：输入「关键词 空格 内容」直接打开；留空 = 只能搜名称
    #[serde(skip_serializing_if = "String::is_empty")]
    pub keyword: String,
    /// 用哪个应用打开（如 Safari、Google Chrome），留空 = 默认应用
    #[serde(skip_serializing_if = "String::is_empty")]
    pub open_with: String,
}

fn ql(name: &str, keyword: &str, link: &str) -> Quicklink {
    Quicklink {
        name: name.into(),
        link: link.into(),
        keyword: keyword.into(),
        open_with: String::new(),
    }
}

/// 第一次运行时自带的快捷链接
pub fn defaults() -> Vec<Quicklink> {
    vec![
        ql("淘宝搜索", "tb", "https://s.taobao.com/search?q={query}"),
        ql("京东搜索", "jd", "https://search.jd.com/Search?keyword={query}"),
        ql("小红书搜索", "xhs", "https://www.xiaohongshu.com/search_result?keyword={query}"),
        ql("抖音搜索", "dy", "https://www.douyin.com/search/{query}"),
        ql("微博搜索", "wb", "https://s.weibo.com/weibo?q={query}"),
        ql("YouTube 搜索", "yt", "https://www.youtube.com/results?search_query={query}"),
        ql("维基百科", "wiki", "https://zh.wikipedia.org/w/index.php?search={query}"),
        ql("高德地图搜索", "map", "https://www.amap.com/search?query={query}"),
    ]
}

/// 设置里「从模板添加」的列表（网址以各网站实际为准，改版后可能需要调整）
pub fn presets() -> Vec<Quicklink> {
    let mut v = defaults();
    v.extend([
        ql("百度地图搜索", "bdmap", "https://map.baidu.com/search/{query}"),
        ql("豆瓣搜索", "db", "https://www.douban.com/search?q={query}"),
        ql("网易云音乐搜索", "music", "https://music.163.com/#/search/m/?s={query}"),
        ql("Stack Overflow", "so-dev", "https://stackoverflow.com/search?q={query}"),
        ql("MDN 文档", "mdn", "https://developer.mozilla.org/zh-CN/search?q={query}"),
        ql("npm 包", "npm", "https://www.npmjs.com/search?q={query}"),
        ql("PyPI 包", "pypi", "https://pypi.org/search/?q={query}"),
        ql("GitHub 仓库（填你的用户名）", "repo", "https://github.com/你的用户名/{query}"),
        ql("打开文稿文件夹", "", "~/Documents"),
        ql("给剪贴板里的网址生成二维码", "qr", "https://api.qrserver.com/v1/create-qr-code/?size=300x300&data={clipboard}"),
        ql("自定义（空白）", "", ""),
    ]);
    v
}

/// 不能用作关键词的内置前缀
pub const BUILTIN_PREFIXES: &[&str] = &[
    "f", "fc", "找", "文件", "file", "内容", "cb", "剪贴板", "sn", "片段", "ai", "问", "fy", "tr", "翻译", "dt", "听写",
    "em", "emoji", "表情", "quit", "kill", "退出", "音量", "vol", "volume",
];

impl Quicklink {
    pub fn id(&self) -> String {
        format!("link:{}", self.name.trim())
    }

    /// 链接里有 {query}，需要输入内容
    pub fn needs_query(&self) -> bool {
        self.link.contains("{query}") || self.link.contains("{argument}")
    }

    /// 输入内容时用的前缀（有关键词用关键词，否则用名称）
    pub fn prefix(&self) -> String {
        let k = self.keyword.trim();
        if k.is_empty() {
            self.name.trim().to_string()
        } else {
            k.to_string()
        }
    }

    /// 打开的目标（占位符已替换）
    pub fn target(&self, query: &str) -> String {
        let link = self.link.trim();
        // 只有用到 {clipboard} 时才读剪贴板
        let clip = if link.contains("{clipboard}") { platform::read_text() } else { None };
        let is_url = is_url(link);
        // 剪贴板内容放进网址时也要编码
        let link = if is_url && link.contains("{clipboard}") {
            link.replace("{clipboard}", &web::encode(clip.as_deref().unwrap_or("").trim()))
        } else {
            link.to_string()
        };
        let expanded = snippets::expand(&link, clip.as_deref()).text;
        let q = if is_url { web::encode(query.trim()) } else { query.trim().to_string() };
        let out = expanded.replace("{query}", &q).replace("{argument}", &q);
        expand_home(&out)
    }

    /// 打开（`query` 为输入的内容）
    pub fn open(&self, query: &str) -> Result<(), String> {
        if self.link.trim().is_empty() {
            return Err(format!("快捷链接「{}」还没有填写链接", self.name));
        }
        let target = self.target(query);
        let mut args: Vec<String> = Vec::new();
        let app = self.open_with.trim();
        if !app.is_empty() {
            args.push("-a".into());
            args.push(app.to_string());
        }
        args.push(target);
        platform::exec("open", &args);
        Ok(())
    }

    /// 列表里显示的说明
    pub fn describe(&self) -> String {
        let link = self.link.trim();
        let mut s = if self.needs_query() {
            format!("输入「{} 内容」直接打开 · {link}", self.prefix())
        } else {
            link.to_string()
        };
        if !self.open_with.trim().is_empty() {
            s.push_str(&format!(" · 用 {} 打开", self.open_with.trim()));
        }
        s
    }
}

pub fn is_url(link: &str) -> bool {
    let l = link.trim();
    !l.starts_with('/') && !l.starts_with('~') && (l.contains("://") || l.starts_with("mailto:") || l.starts_with("tel:"))
}

fn expand_home(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest).display().to_string();
        }
    }
    if s == "~" {
        if let Some(h) = dirs::home_dir() {
            return h.display().to_string();
        }
    }
    s.to_string()
}

/// 某个结果的自定义设置：别名、置顶、全局快捷键
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemCustom {
    /// 结果的 id，例如 "app:/Applications/WeChat.app"、"cmd:lock"、"link:淘宝搜索"、"snip:邮件模板"
    pub id: String,
    /// 显示名称（只用于设置界面）
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub alias: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hotkey: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

impl ItemCustom {
    pub fn is_empty(&self) -> bool {
        self.alias.trim().is_empty() && self.hotkey.trim().is_empty() && !self.pinned
    }

    /// 应用的路径（id 是 app:… 时）
    pub fn app_path(&self) -> Option<PathBuf> {
        self.id.strip_prefix("app:").map(PathBuf::from)
    }
}

/// 可以设置别名 / 置顶 / 快捷键的结果
pub fn customizable(id: &str) -> bool {
    ["app:", "cmd:", "link:", "snip:", "ai:cmd:", "file:", "script:"].iter().any(|p| id.starts_with(p))
}

/// 别名匹配分数：完全一样排第一，前缀匹配也靠前
pub fn alias_score(alias: &str, q: &str) -> Option<i64> {
    let a = alias.trim().to_lowercase();
    if a.is_empty() {
        return None;
    }
    let q = q.trim().to_lowercase();
    if a == q {
        Some(5000)
    } else if q.chars().count() >= 1 && a.starts_with(&q) {
        Some(1500 - a.chars().count() as i64)
    } else {
        None
    }
}

/// 应用快捷键：应用在最前面就隐藏，否则打开 / 切换过去
pub fn toggle_app(path: &std::path::Path) {
    if let Some((pid, front)) = platform::frontmost_app() {
        if front == path && pid != std::process::id() as i32 {
            platform::hide_app(pid);
            return;
        }
    }
    platform::open_path(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_placeholder() {
        let l = ql("淘宝", "tb", "https://s.taobao.com/search?q={query}");
        assert!(l.needs_query());
        assert_eq!(l.target("机械 键盘"), "https://s.taobao.com/search?q=%E6%9C%BA%E6%A2%B0%20%E9%94%AE%E7%9B%98");
        assert_eq!(l.prefix(), "tb");
        let p = ql("项目", "", "~/Projects/{query}");
        assert!(!is_url(&p.link));
        assert!(p.target("rayc n").ends_with("/Projects/rayc n"));
        assert_eq!(p.prefix(), "项目");
    }

    #[test]
    fn plain_link() {
        let l = ql("GitHub", "", "https://github.com");
        assert!(!l.needs_query());
        assert_eq!(l.target(""), "https://github.com");
        assert!(is_url("obsidian://open?vault=x"));
        assert!(!is_url("/Users/a"));
    }

    #[test]
    fn aliases() {
        assert_eq!(alias_score("wx", "wx"), Some(5000));
        assert!(alias_score("code", "co").is_some());
        assert_eq!(alias_score("code", "x"), None);
        assert_eq!(alias_score("", "x"), None);
    }

    #[test]
    fn defaults_have_no_conflicts() {
        for l in defaults() {
            assert!(!BUILTIN_PREFIXES.contains(&l.keyword.as_str()), "{}", l.keyword);
            assert!(web::find(&l.keyword).is_none(), "{}", l.keyword);
        }
        let item = ItemCustom::default();
        assert!(item.is_empty());
    }
}
