//! 菜单栏图标（放大镜），点击弹出菜单

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::app::Shared;

pub fn create(shared: Shared, hotkey_label: &str) -> Result<TrayIcon, String> {
    let menu = Menu::new();
    let show = MenuItem::new(format!("打开 RayCN（{hotkey_label}）"), true, None);
    let clip = MenuItem::new("剪贴板历史", true, None);
    let snip = MenuItem::new("文本片段", true, None);
    let ai_chat = MenuItem::new("AI 对话", true, None);
    let translate = MenuItem::new("翻译", true, None);
    let dictate = MenuItem::new("开始听写", true, None);
    let rescan = MenuItem::new("重新扫描应用", true, None);
    let config = MenuItem::new("设置…", true, None);
    let quit = MenuItem::new("退出 RayCN", true, None);

    menu.append(&show).map_err(|e| e.to_string())?;
    menu.append(&clip).map_err(|e| e.to_string())?;
    menu.append(&snip).map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator()).map_err(|e| e.to_string())?;
    menu.append(&ai_chat).map_err(|e| e.to_string())?;
    menu.append(&translate).map_err(|e| e.to_string())?;
    menu.append(&dictate).map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator()).map_err(|e| e.to_string())?;
    menu.append(&rescan).map_err(|e| e.to_string())?;
    menu.append(&config).map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator()).map_err(|e| e.to_string())?;
    menu.append(&quit).map_err(|e| e.to_string())?;

    let show_id = show.id().clone();
    let clip_id = clip.id().clone();
    let snip_id = snip.id().clone();
    let ai_id = ai_chat.id().clone();
    let tr_id = translate.id().clone();
    let dt_id = dictate.id().clone();
    let rescan_id = rescan.id().clone();
    let config_id = config.id().clone();
    let quit_id = quit.id().clone();

    // macOS 上菜单回调在主线程执行
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let id = event.id;
        if id == show_id {
            shared.show_with(None);
        } else if id == clip_id {
            shared.show_with(Some("cb ".to_string()));
        } else if id == snip_id {
            shared.show_with(Some("sn ".to_string()));
        } else if id == ai_id {
            shared.show_with(Some("ai ".to_string()));
        } else if id == tr_id {
            shared.show_with(Some("fy ".to_string()));
        } else if id == dt_id {
            shared.dictate();
        } else if id == rescan_id {
            shared.request_rescan();
        } else if id == config_id {
            shared.open_settings();
        } else if id == quit_id {
            crate::platform::close_quick_look();
            std::process::exit(0);
        }
    }));

    const SIZE: u32 = 36;
    let icon = Icon::from_rgba(magnifier_rgba(SIZE), SIZE, SIZE).map_err(|e| e.to_string())?;

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("RayCN 启动器")
        .with_icon(icon)
        .with_icon_as_template(true)
        .build()
        .map_err(|e| e.to_string())
}

/// 用代码画一个放大镜（模板图标：黑色 + 透明度，系统会自动适配深浅色菜单栏）
fn magnifier_rgba(size: u32) -> Vec<u8> {
    let s = size as f32 / 36.0;
    let (cx, cy, r, ring) = (15.0 * s, 15.0 * s, 9.5 * s, 2.8 * s);
    let (ax, ay, bx, by, handle) = (22.5 * s, 22.5 * s, 31.0 * s, 31.0 * s, 1.9 * s);

    let mut buf = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);

            let d_ring = (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r).abs() - ring / 2.0;

            // 点到线段的距离
            let (vx, vy) = (bx - ax, by - ay);
            let t = (((px - ax) * vx + (py - ay) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
            let (qx, qy) = (ax + t * vx, ay + t * vy);
            let d_handle = ((px - qx).powi(2) + (py - qy).powi(2)).sqrt() - handle;

            let alpha = (0.5 - d_ring.min(d_handle)).clamp(0.0, 1.0);
            let i = ((y * size + x) * 4) as usize;
            buf[i + 3] = (alpha * 255.0) as u8;
        }
    }
    buf
}
