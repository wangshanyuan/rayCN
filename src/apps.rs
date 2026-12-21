//! 扫描 macOS 上已安装的 .app，并读取中文本地化名称（例如 "System Settings" -> "系统设置"）

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::matcher::build_keys;

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub path: PathBuf,
    /// 显示名称（优先中文）
    pub name: String,
    pub keys: Vec<String>,
}

/// 本地化目录 / loctable 中可能出现的简体中文语言代码
const ZH_LANGS: [&str; 6] = ["zh_CN", "zh-Hans", "zh_Hans", "zh-Hans-CN", "zh_SG", "zh"];

pub fn scan() -> Vec<AppEntry> {
    let mut roots: Vec<PathBuf> = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for root in &roots {
        walk(root, 0, &mut out, &mut seen);
    }

    // 访达不在常规目录里，单独加上
    let finder = Path::new("/System/Library/CoreServices/Finder.app");
    if finder.exists() && seen.insert(finder.to_path_buf()) {
        if let Some(app) = load_app(finder) {
            out.push(app);
        }
    }

    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<AppEntry>, seen: &mut HashSet<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        let file_name = entry.file_name();
        if file_name.to_string_lossy().starts_with('.') {
            continue;
        }
        let is_app = path.extension().and_then(|e| e.to_str()) == Some("app");
        if is_app {
            if seen.insert(path.clone()) {
                if let Some(app) = load_app(&path) {
                    out.push(app);
                }
            }
        } else if depth < 2 && path.is_dir() {
            // 例如 /Applications/Utilities、/Applications/Adobe xxx/
            walk(&path, depth + 1, out, seen);
        }
    }
}

fn load_app(path: &Path) -> Option<AppEntry> {
    let stem = path.file_stem()?.to_string_lossy().to_string();

    let info = plist::Value::from_file(path.join("Contents/Info.plist")).ok();
    let dict = info.as_ref().and_then(|v| v.as_dictionary());
    let get = |key: &str| -> Option<String> {
        dict.and_then(|d| d.get(key))
            .and_then(|v| v.as_string())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    // 纯后台程序不显示
    let background_only = dict
        .and_then(|d| d.get("LSBackgroundOnly"))
        .and_then(|v| v.as_boolean())
        .unwrap_or(false);
    if background_only {
        return None;
    }

    let english = get("CFBundleDisplayName")
        .or_else(|| get("CFBundleName"))
        .unwrap_or_else(|| stem.clone());
    let chinese = chinese_name(path);

    let name = chinese.clone().unwrap_or_else(|| stem.clone());
    let keys = build_keys(&[&name, &stem, &english]);

    Some(AppEntry {
        path: path.to_path_buf(),
        name,
        keys,
    })
}

/// 读取应用的简体中文名称
fn chinese_name(app: &Path) -> Option<String> {
    let res = app.join("Contents/Resources");

    // 1. 新版系统应用：InfoPlist.loctable（一个包含所有语言的 plist）
    if let Ok(v) = plist::Value::from_file(res.join("InfoPlist.loctable")) {
        if let Some(d) = v.as_dictionary() {
            for lang in ZH_LANGS {
                if let Some(ld) = d.get(lang).and_then(|x| x.as_dictionary()) {
                    if let Some(name) = pick_name(ld) {
                        return Some(name);
                    }
                }
            }
        }
    }

    // 2. 传统方式：zh_CN.lproj/InfoPlist.strings
    for lang in ZH_LANGS {
        let file = res.join(format!("{lang}.lproj")).join("InfoPlist.strings");
        if file.exists() {
            if let Some(name) = parse_strings_file(&file) {
                return Some(name);
            }
        }
    }
    None
}

fn pick_name(d: &plist::Dictionary) -> Option<String> {
    for key in ["CFBundleDisplayName", "CFBundleName"] {
        if let Some(s) = d.get(key).and_then(|v| v.as_string()) {
            let s = s.trim();
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// .strings 文件可能是二进制 plist、XML plist，或者 UTF-8 / UTF-16 的文本格式
fn parse_strings_file(path: &Path) -> Option<String> {
    if let Ok(v) = plist::Value::from_file(path) {
        if let Some(d) = v.as_dictionary() {
            return pick_name(d);
        }
    }
    let bytes = fs::read(path).ok()?;
    let text = decode_text(&bytes);
    strings_lookup(&text, "CFBundleDisplayName").or_else(|| strings_lookup(&text, "CFBundleName"))
}

fn decode_text(bytes: &[u8]) -> String {
    fn utf16(bytes: &[u8], le: bool) -> String {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        utf16(&bytes[2..], true)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        utf16(&bytes[2..], false)
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// 解析 `"CFBundleDisplayName" = "微信";` 这种格式
fn strings_lookup(text: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    for line in text.lines() {
        let l = line.trim();
        let rest = if let Some(r) = l.strip_prefix(quoted.as_str()) {
            r
        } else if let Some(r) = l.strip_prefix(key) {
            r
        } else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else { continue };
        let Some(rest) = rest.trim_start().strip_prefix('"') else { continue };

        let mut value = String::new();
        let mut escaped = false;
        for c in rest.chars() {
            if escaped {
                value.push(if c == 'n' { '\n' } else { c });
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                break;
            } else {
                value.push(c);
            }
        }
        let value = value.trim().to_string();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}
