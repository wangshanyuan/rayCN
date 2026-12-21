//! 用系统接口取图标和缩略图，不启动任何子进程
//!
//! 以前用 `qlmanage -t` 生成，打包成 .app 后每个 qlmanage 进程都会在程序坞里出现一个图标，
//! 而且它是命令行程序，不响应程序坞里的「退出」，卡住时就一直挂在那里。现在改成：
//! - 文件缩略图：QuickLook 的 `QLThumbnailImageCreate`（和访达用的是同一套缩略图服务，在后台 XPC 服务里生成）
//! - 应用 / 文件图标：`NSWorkspace iconForFile:`（访达里看到的图标，包括只有 Assets.car 的新版应用）
//!
//! 结果统一画到 RGBA 位图里，返回 (宽, 高, 未预乘透明度的 RGBA)。

use std::path::Path;

pub type Rgba = (u32, u32, Vec<u8>);

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    use super::Rgba;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }
    unsafe impl RefEncode for CGRect {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    /// CGImageRef（不透明类型）
    #[repr(C)]
    struct CGImage {
        _private: [u8; 0],
    }
    unsafe impl RefEncode for CGImage {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }

    type CFTypeRef = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: CFTypeRef,
            buffer: *const u8,
            len: isize,
            is_directory: u8,
        ) -> CFTypeRef;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(cs: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> *mut c_void;
        fn CGContextRelease(c: *mut c_void);
        fn CGContextDrawImage(c: *mut c_void, rect: CGRect, image: *mut CGImage);
        fn CGContextSetInterpolationQuality(c: *mut c_void, quality: i32);
        fn CGImageGetWidth(image: *mut CGImage) -> usize;
        fn CGImageGetHeight(image: *mut CGImage) -> usize;
        fn CGImageRelease(image: *mut CGImage);
    }

    extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    /// kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big = RGBA
    const RGBA_PREMULTIPLIED: u32 = 1 | (4 << 12);
    const RTLD_LAZY: i32 = 1;
    /// kCGInterpolationHigh
    const INTERPOLATION_HIGH: i32 = 3;

    type QlCreate = unsafe extern "C" fn(CFTypeRef, CFTypeRef, CGSize, CFTypeRef) -> *mut CGImage;

    /// QLThumbnailImageCreate 已被标记为过时但仍然可用；运行时查找，万一以后的系统去掉了也不会启动失败
    fn ql_create() -> Option<QlCreate> {
        static F: OnceLock<usize> = OnceLock::new();
        let addr = *F.get_or_init(|| unsafe {
            let path = CString::new("/System/Library/Frameworks/QuickLook.framework/QuickLook").unwrap_or_default();
            let h = dlopen(path.as_ptr(), RTLD_LAZY);
            if h.is_null() {
                return 0;
            }
            let name = CString::new("QLThumbnailImageCreate").unwrap_or_default();
            dlsym(h, name.as_ptr()) as usize
        });
        if addr == 0 {
            None
        } else {
            Some(unsafe { std::mem::transmute::<usize, QlCreate>(addr) })
        }
    }

    /// 把 CGImage 等比缩放画到 max×max 以内的位图里
    unsafe fn draw(image: *mut CGImage, max: u32) -> Option<Rgba> {
        let (iw, ih) = (CGImageGetWidth(image) as f64, CGImageGetHeight(image) as f64);
        if iw < 1.0 || ih < 1.0 {
            return None;
        }
        let scale = (max as f64 / iw.max(ih)).min(1.0);
        let w = ((iw * scale).round() as usize).max(1);
        let h = ((ih * scale).round() as usize).max(1);
        let mut buf = vec![0u8; w * h * 4];
        let cs = CGColorSpaceCreateDeviceRGB();
        let ctx = CGBitmapContextCreate(buf.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, cs, RGBA_PREMULTIPLIED);
        CGColorSpaceRelease(cs);
        if ctx.is_null() {
            return None;
        }
        CGContextSetInterpolationQuality(ctx, INTERPOLATION_HIGH);
        let rect = CGRect {
            origin: CGPoint::default(),
            size: CGSize {
                width: w as f64,
                height: h as f64,
            },
        };
        CGContextDrawImage(ctx, rect, image);
        CGContextRelease(ctx);
        unpremultiply(&mut buf);
        if buf.chunks_exact(4).all(|p| p[3] == 0) {
            return None;
        }
        Some((w as u32, h as u32, buf))
    }

    fn unpremultiply(buf: &mut [u8]) {
        for p in buf.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }

    /// 文件缩略图（PDF 第一页、图片、视频画面……）；这种文件没有缩略图时返回 None
    pub fn thumbnail(path: &Path, max: u32) -> Option<Rgba> {
        let create = ql_create()?;
        let bytes = path.as_os_str().as_bytes();
        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(null(), bytes.as_ptr(), bytes.len() as isize, path.is_dir() as u8);
            if url.is_null() {
                return None;
            }
            // 按 2 倍生成，在高分屏上更清楚
            let size = CGSize {
                width: (max * 2) as f64,
                height: (max * 2) as f64,
            };
            let image = create(null(), url, size, null());
            CFRelease(url);
            if image.is_null() {
                return None;
            }
            let out = draw(image, max * 2);
            CGImageRelease(image);
            out
        }
    }

    /// 访达里看到的图标（应用、文件夹、任意文件）
    pub fn icon(path: &Path, max: u32) -> Option<Rgba> {
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        objc2::rc::autoreleasepool(|_| unsafe {
            let s: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()];
            if s.is_null() {
                return None;
            }
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            if ws.is_null() {
                return None;
            }
            let img: *mut AnyObject = msg_send![ws, iconForFile: s];
            if img.is_null() {
                return None;
            }
            // 按 2 倍尺寸取图标里最合适的那一张
            let px = (max * 2) as f64;
            let mut rect = CGRect {
                origin: CGPoint::default(),
                size: CGSize { width: px, height: px },
            };
            let nil: *mut AnyObject = null_mut();
            let rect_ptr: *mut CGRect = &mut rect;
            let cg: *mut CGImage = msg_send![img, CGImageForProposedRect: rect_ptr, context: nil, hints: nil];
            if cg.is_null() {
                return None;
            }
            // cg 归 NSImage 所有，不需要释放
            draw(cg, max * 2)
        })
    }
}

#[cfg(target_os = "macos")]
pub use imp::{icon, thumbnail};

#[cfg(not(target_os = "macos"))]
pub fn thumbnail(_path: &Path, _max: u32) -> Option<Rgba> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn icon(_path: &Path, _max: u32) -> Option<Rgba> {
    None
}

/// 保存成 PNG（缓存用）
pub fn save_png(img: &Rgba, out: &Path) -> bool {
    let (w, h, data) = img;
    image::save_buffer_with_format(out, data, *w, *h, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn finder_icon_of_app() {
        let (w, h, data) = icon(Path::new("/System/Applications/Calculator.app"), 64).expect("应该能取到计算器的图标");
        assert!(w >= 64 && h >= 64);
        assert_eq!(data.len(), (w * h * 4) as usize);
        // 不能是全透明
        assert!(data.chunks_exact(4).any(|p| p[3] > 200));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn png_round_trip() {
        let img = icon(Path::new("/System/Applications/Calculator.app"), 32).unwrap();
        let out = std::env::temp_dir().join(format!("raycn-thumb-test-{}.png", std::process::id()));
        assert!(save_png(&img, &out));
        let back = image::open(&out).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (img.0, img.1));
        let _ = std::fs::remove_file(&out);
    }
}
