use crate::AppState;
use serde::Deserialize;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// 打开（或聚焦）设置窗口。
pub fn show_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    match WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("Xsnap 设置")
        .inner_size(980.0, 680.0)
        .min_inner_size(820.0, 580.0)
        .resizable(true)
        .center()
        .build()
    {
        Ok(window) => {
            let _ = window.set_focus();
        }
        Err(err) => eprintln!("[xsnap] 创建设置窗口失败: {err}"),
    }
}

/// 打开（或聚焦）赞赏窗口。
pub fn show_donate(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("donate") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    if let Err(err) =
        WebviewWindowBuilder::new(app, "donate", WebviewUrl::App("donate.html".into()))
            .title("赞赏 Xsnap")
            .inner_size(640.0, 560.0)
            .resizable(false)
            .center()
            .build()
    {
        eprintln!("[xsnap] 创建赞赏窗口失败: {err}");
    }
}

/// 贴图窗口的屏幕边界（逻辑 DIP）。
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PinBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 创建置顶贴图窗口。
#[tauri::command]
pub fn create_pin(app: AppHandle, data_url: String, bounds: PinBounds) -> Result<(), String> {
    let state = app.state::<AppState>();
    let index = state
        .pin_counter
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let label = format!("pin-{index}");
    state
        .pin_images
        .lock()
        .unwrap()
        .insert(label.clone(), data_url);
    let width = bounds.width.max(1.0);
    let height = bounds.height.max(1.0);
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("pin.html".into()))
        .title("Xsnap 贴图")
        .inner_size(width, height)
        .position(bounds.x, bounds.y)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .transparent(true)
        .build()
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 贴图页面读取自己的图片数据。
#[tauri::command]
pub fn pin_get_image(app: AppHandle, window: tauri::WebviewWindow) -> Option<String> {
    let state = app.state::<AppState>();
    let label = window.label().to_string();
    let image = state.pin_images.lock().unwrap().get(&label).cloned();
    image
}

/// 赞赏页收款码（编译期嵌入，避免打包后路径问题）。
#[tauri::command]
pub fn get_donate_images() -> serde_json::Value {
    use base64::Engine;
    let alipay = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../resources/donate/alipay.png"));
    let wechat = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../resources/donate/wechat.png"));
    serde_json::json!({
        "alipay": format!("data:image/png;base64,{alipay}"),
        "wechat": format!("data:image/png;base64,{wechat}")
    })
}

/// 系统托盘：左键打开设置，右键菜单提供截图/设置/赞赏/检查更新/退出。
pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    use std::sync::atomic::Ordering;
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let capture_item = MenuItem::with_id(app, "capture", "截图", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "settings", "设置…", true, None::<&str>)?;
    let donate_item = MenuItem::with_id(app, "donate", "赞赏…", true, None::<&str>)?;
    let check_item = MenuItem::with_id(app, "check-update", "检查更新", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 Xsnap", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &capture_item,
            &settings_item,
            &donate_item,
            &check_item,
            &separator,
            &quit_item,
        ],
    )?;

    #[cfg(target_os = "macos")]
    let icon = tauri::image::Image::from_bytes(include_bytes!(
        "../../resources/tray/trayTemplate@2x.png"
    ))?;
    #[cfg(not(target_os = "macos"))]
    let icon =
        tauri::image::Image::from_bytes(include_bytes!("../../resources/tray/tray.png"))?;

    let mut builder = TrayIconBuilder::with_id("xsnap-tray")
        .icon(icon)
        .tooltip("Xsnap 截图")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "capture" => crate::overlay::start_capture(app),
            "settings" => show_settings(app),
            "donate" => show_donate(app),
            "check-update" => {
                show_settings(app);
                let _ = tauri::Emitter::emit(app, "xsnap:navigate", "about");
            }
            "quit" => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.quitting.store(true, Ordering::SeqCst);
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_settings(tray.app_handle());
            }
        });
    #[cfg(target_os = "macos")]
    {
        builder = builder.icon_as_template(true);
    }
    builder.build(app)?;
    Ok(())
}
