//! 构建脚本：用 swiftc 编译听写小工具 helpers/dictate.swift → raycn-dictate
//!
//! 需要 Xcode 命令行工具（xcode-select --install）。编译失败不会影响 RayCN 本身，只是听写不可用。
//! 编译结果复制到 target/<debug|release>/raycn-dictate（和 raycast-cn 放在一起，打包脚本会带上它）。

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=helpers/dictate.swift");
    println!("cargo:rerun-if-changed=helpers/dictate-Info.plist");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        println!("cargo:rustc-env=RAYCN_DICTATE_HELPER=");
        return;
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let src = manifest.join("helpers/dictate.swift");
    let plist = manifest.join("helpers/dictate-Info.plist");
    let out = out_dir.join("raycn-dictate");

    let swift_args = |cmd: &mut Command| {
        cmd.arg("-O")
            .arg(&src)
            .arg("-o")
            .arg(&out)
            // 把 Info.plist（麦克风 / 语音识别权限说明）嵌入可执行文件
            .args(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist", "-Xlinker"])
            .arg(&plist);
    };

    let mut xcrun = Command::new("xcrun");
    xcrun.args(["--sdk", "macosx", "swiftc"]);
    swift_args(&mut xcrun);
    let mut ok = matches!(xcrun.status(), Ok(s) if s.success());
    if !ok {
        let mut swiftc = Command::new("swiftc");
        swift_args(&mut swiftc);
        ok = matches!(swiftc.status(), Ok(s) if s.success());
    }

    if ok && out.is_file() {
        // OUT_DIR = target/<profile>/build/raycast-cn-xxxx/out
        if let Some(profile_dir) = out_dir.ancestors().nth(3) {
            let _ = fs::copy(&out, profile_dir.join("raycn-dictate"));
        }
        println!("cargo:rustc-env=RAYCN_DICTATE_HELPER={}", out.display());
    } else {
        println!("cargo:warning=听写组件 raycn-dictate 编译失败（需要 Xcode 命令行工具：xcode-select --install），听写功能暂不可用，其他功能不受影响");
        println!("cargo:rustc-env=RAYCN_DICTATE_HELPER=");
    }
}
