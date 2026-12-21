use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use pinyin::ToPinyin;

/// 把中文转成（全拼, 首字母），英文单词保持原样（小写），首字母取每个单词首字母。
/// 例："微信" -> ("weixin", "wx")；"Visual Studio Code" -> ("visualstudiocode", "vsc")
pub fn pinyin_forms(s: &str) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    let mut in_word = false;

    for ch in s.chars() {
        if let Some(p) = ch.to_pinyin() {
            full.push_str(p.plain());
            initials.push_str(p.first_letter());
            in_word = false;
        } else if ch.is_alphanumeric() {
            for c in ch.to_lowercase() {
                full.push(c);
            }
            if !in_word {
                for c in ch.to_lowercase() {
                    initials.push(c);
                }
            }
            in_word = true;
        } else {
            in_word = false;
        }
    }
    (full, initials)
}

/// 为一组名称生成搜索关键字：原名（小写）、全拼、首字母
pub fn build_keys(names: &[&str]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !s.is_empty() && !keys.contains(&s) {
            keys.push(s);
        }
    };

    for name in names {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        push(name.to_lowercase());
        let (full, initials) = pinyin_forms(name);
        push(full);
        // 单个字母的首字母太宽泛，忽略
        if initials.chars().count() >= 2 {
            push(initials);
        }
    }
    keys
}

pub struct Matcher {
    inner: SkimMatcherV2,
}

impl Matcher {
    pub fn new() -> Self {
        Self {
            inner: SkimMatcherV2::default(),
        }
    }

    /// 返回匹配分数，越高越好；None 表示不匹配
    pub fn score(&self, keys: &[String], query: &str) -> Option<i64> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Some(0);
        }
        let compact: String = q.chars().filter(|c| !c.is_whitespace()).collect();

        let mut best: Option<i64> = None;
        for (i, key) in keys.iter().enumerate() {
            let primary_bonus = if i == 0 { 30 } else { 0 };
            let len_penalty = key.chars().count().min(100) as i64;

            let s = if *key == q || *key == compact {
                Some(1000)
            } else if key.starts_with(&q) || key.starts_with(&compact) {
                Some(700 - len_penalty)
            } else if key.contains(&q) || key.contains(&compact) {
                Some(400 - len_penalty)
            } else {
                self.inner.fuzzy_match(key, &compact).map(|f| f.min(300))
            };

            if let Some(s) = s {
                let s = s + primary_bonus;
                best = Some(best.map_or(s, |b| b.max(s)));
            }
        }
        best
    }
}
