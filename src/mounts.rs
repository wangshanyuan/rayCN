//! 挂载的磁盘：本机磁盘、外接硬盘、网络盘（SMB / NFS / AFP / WebDAV）
//!
//! 用 `getfsstat(MNT_NOWAIT)` 读内核里现有的挂载表：不访问网络，网络盘断线、服务器没响应时也不会卡住。
//! 判断一个路径能不能访问时也只看挂载表，不对网络路径做 stat（断线的网络盘上 stat 可能卡几分钟）。

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct Mount {
    /// 挂载点，例如 /Volumes/NAS
    pub path: PathBuf,
    /// 文件系统类型：apfs、smbfs、nfs、afpfs、webdav、exfat……
    pub fstype: String,
    /// 来源，例如 //user@192.168.1.10/share
    pub from: String,
    /// 本机磁盘（MNT_LOCAL）
    pub local: bool,
    /// 在访达里显示（没有 nobrowse 标记）
    pub browsable: bool,
}

const NETWORK_TYPES: &[&str] = &["smbfs", "nfs", "afpfs", "webdav", "cifs", "ftp"];
/// 不是本机磁盘、但也不是网络盘的系统挂载
const VIRTUAL_TYPES: &[&str] = &["autofs", "devfs", "nullfs", "fdesc"];

impl Mount {
    pub fn is_network(&self) -> bool {
        NETWORK_TYPES.contains(&self.fstype.as_str()) || (!self.local && !VIRTUAL_TYPES.contains(&self.fstype.as_str()))
    }

    /// 网络盘的协议名，界面上显示用
    pub fn kind_label(&self) -> &str {
        match self.fstype.as_str() {
            "smbfs" => "SMB",
            "nfs" => "NFS",
            "afpfs" => "AFP",
            "webdav" => "WebDAV",
            "ftp" => "FTP",
            other => other,
        }
    }
}

/// 当前所有挂载
pub fn list() -> Vec<Mount> {
    imp::list()
}

/// 包含这个路径的挂载（挂载点最长的那个）
pub fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    mounts.iter().filter(|m| path.starts_with(&m.path)).max_by_key(|m| m.path.as_os_str().len())
}

/// /Volumes/NAS/资料 → "NAS"
pub fn volume_name(path: &Path) -> Option<String> {
    let rest = path.strip_prefix("/Volumes").ok()?;
    rest.components().next().map(|c| c.as_os_str().to_string_lossy().to_string())
}

/// 路径在 /Volumes 下面，但那块盘现在没挂上
pub fn is_unmounted_volume(mounts: &[Mount], path: &Path) -> bool {
    match volume_name(path) {
        Some(name) => {
            let point = Path::new("/Volumes").join(name);
            !mounts.iter().any(|m| m.path == point)
        }
        None => false,
    }
}

/// 路径在网络盘上（包括已经断开的 /Volumes 下的盘，它们的情况未知，按网络盘处理）
pub fn is_network_path(mounts: &[Mount], path: &Path) -> bool {
    match mount_of(mounts, path) {
        // 落在根目录（/）上的 /Volumes/xxx 说明那块盘没挂上
        Some(m) if m.path == Path::new("/") => is_unmounted_volume(mounts, path),
        Some(m) => m.is_network(),
        None => false,
    }
}

/// 路径现在能不能访问：所在的盘挂着就算能（不对网络路径做 stat）
pub fn is_available(mounts: &[Mount], path: &Path) -> bool {
    !is_unmounted_volume(mounts, path)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, CStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    use super::Mount;

    /// struct statfs（64 位 inode 版本，sizeof = 2168）
    #[repr(C)]
    struct StatFs {
        f_bsize: u32,
        f_iosize: i32,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_fsid: [i32; 2],
        f_owner: u32,
        f_type: u32,
        f_flags: u32,
        f_fssubtype: u32,
        f_fstypename: [c_char; 16],
        f_mntonname: [c_char; 1024],
        f_mntfromname: [c_char; 1024],
        f_flags_ext: u32,
        f_reserved: [u32; 7],
    }

    const MNT_NOWAIT: i32 = 2;
    const MNT_LOCAL: u32 = 0x0000_1000;
    const MNT_DONTBROWSE: u32 = 0x0010_0000;

    extern "C" {
        #[cfg_attr(target_arch = "x86_64", link_name = "getfsstat$INODE64")]
        fn getfsstat(buf: *mut StatFs, bufsize: i32, mode: i32) -> i32;
    }

    fn c_str(buf: &[c_char]) -> String {
        // 保证以 0 结尾再转换
        if !buf.contains(&0) {
            return String::new();
        }
        unsafe { CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned() }
    }

    pub fn list() -> Vec<Mount> {
        unsafe {
            let n = getfsstat(std::ptr::null_mut(), 0, MNT_NOWAIT);
            if n <= 0 {
                return Vec::new();
            }
            // 多留一些位置：两次调用之间可能又挂上了新的盘
            let cap = n as usize + 8;
            let mut buf: Vec<StatFs> = Vec::with_capacity(cap);
            let bytes = (cap * std::mem::size_of::<StatFs>()) as i32;
            let got = getfsstat(buf.as_mut_ptr(), bytes, MNT_NOWAIT);
            if got <= 0 {
                return Vec::new();
            }
            buf.set_len((got as usize).min(cap));
            buf.iter()
                .map(|s| {
                    let on = c_str(&s.f_mntonname);
                    Mount {
                        path: PathBuf::from(std::ffi::OsStr::from_bytes(on.as_bytes())),
                        fstype: c_str(&s.f_fstypename),
                        from: c_str(&s.f_mntfromname),
                        local: s.f_flags & MNT_LOCAL != 0,
                        browsable: s.f_flags & MNT_DONTBROWSE == 0,
                    }
                })
                .filter(|m| !m.path.as_os_str().is_empty())
                .collect()
        }
    }

    #[cfg(test)]
    #[test]
    fn struct_size() {
        assert_eq!(std::mem::size_of::<StatFs>(), 2168);
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn list() -> Vec<super::Mount> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(path: &str, fstype: &str, local: bool) -> Mount {
        Mount {
            path: PathBuf::from(path),
            fstype: fstype.into(),
            from: String::new(),
            local,
            browsable: true,
        }
    }

    #[test]
    fn classify() {
        let mounts = vec![
            m("/", "apfs", true),
            m("/System/Volumes/Data", "apfs", true),
            m("/System/Volumes/Data/home", "autofs", false),
            m("/Volumes/NAS", "smbfs", false),
            m("/Volumes/Work", "apfs", true),
            m("/Users/a/Kiri", "nfs", false),
        ];
        assert!(is_network_path(&mounts, Path::new("/Volumes/NAS/资料/a.pdf")));
        assert!(!is_network_path(&mounts, Path::new("/Volumes/Work/x")));
        assert!(is_network_path(&mounts, Path::new("/Users/a/Kiri/x")));
        assert!(!is_network_path(&mounts, Path::new("/Users/a/Documents")));
        assert!(!mounts[2].is_network());
        // 没挂上的盘
        assert!(is_unmounted_volume(&mounts, Path::new("/Volumes/Backup/x")));
        assert!(!is_available(&mounts, Path::new("/Volumes/Backup/x")));
        assert!(is_network_path(&mounts, Path::new("/Volumes/Backup/x")));
        assert!(is_available(&mounts, Path::new("/Volumes/NAS/x")));
        assert_eq!(volume_name(Path::new("/Volumes/NAS/资料")), Some("NAS".into()));
        assert_eq!(volume_name(Path::new("/Users/a")), None);
        assert_eq!(mount_of(&mounts, Path::new("/Volumes/NAS/a")).map(|m| m.kind_label()), Some("SMB"));
    }

    /// 实际读一次挂载表：一定有根目录
    #[test]
    #[cfg(target_os = "macos")]
    fn real_mounts() {
        let list = list();
        let root = list.iter().find(|m| m.path == Path::new("/")).expect("应该有根目录 /");
        assert!(root.local);
        assert!(!root.fstype.is_empty());
        assert!(!is_network_path(&list, Path::new("/Applications")));
    }
}
