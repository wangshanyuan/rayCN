//! 加载系统中文字体（egui 默认字体不含中文）

use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui;

/// 返回成功加载的字体路径
pub fn install(ctx: &egui::Context, custom: Option<&str>) -> Option<String> {
    for path in candidates(custom) {
        let Ok(bytes) = fs::read(&path) else { continue };
        let index = pick_face(&bytes);
        // 先验证能解析，避免 egui 加载失败直接 panic
        if ttf_parser::Face::parse(&bytes, index).is_err() {
            continue;
        }

        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;

        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("cjk".to_owned(), data);
        if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            list.insert(0, "cjk".to_owned());
        }
        if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
            list.push("cjk".to_owned());
        }
        ctx.set_fonts(fonts);
        return Some(path.display().to_string());
    }
    None
}

fn candidates(custom: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(c) = custom {
        out.push(PathBuf::from(c));
    }
    out.push(PathBuf::from("/System/Library/Fonts/PingFang.ttc"));
    // 新版 macOS 把苹方放在动态下载的字体资源目录里
    out.extend(assets_pingfang());
    for p in [
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Supplemental/Songti.ttc",
        "/Library/Fonts/Arial Unicode.ttf",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ] {
        out.push(PathBuf::from(p));
    }
    out
}

fn assets_pingfang() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(Path::new("/System/Library/AssetsV2")) else { return out };
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with("com_apple_MobileAsset_Font") {
            continue;
        }
        let Ok(rd2) = fs::read_dir(e.path()) else { continue };
        for e2 in rd2.flatten() {
            let p = e2.path().join("AssetData").join("PingFang.ttc");
            if p.exists() {
                out.push(p);
            }
        }
    }
    out
}

/// 在 .ttc 字体集合里优先挑选简体中文（SC / GB）常规字重
fn pick_face(data: &[u8]) -> u32 {
    let count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    let mut best = (0u32, i32::MIN);
    for i in 0..count {
        let Ok(face) = ttf_parser::Face::parse(data, i) else { continue };
        let mut name = String::new();
        for rec in face.names() {
            if rec.name_id == ttf_parser::name_id::FULL_NAME {
                if let Some(s) = rec.to_string() {
                    name = s;
                    break;
                }
            }
        }
        let score = rank(&name);
        if score > best.1 {
            best = (i, score);
        }
    }
    best.0
}

fn rank(name: &str) -> i32 {
    let mut s = 0;
    if name.contains(" SC") || name.contains("GB") {
        s += 10;
    }
    if name.contains("Regular") {
        s += 3;
    } else if name.contains("Medium") {
        s += 2;
    }
    if name.contains("Light") || name.contains("Thin") || name.contains("Ultralight") {
        s -= 2;
    }
    s
}
