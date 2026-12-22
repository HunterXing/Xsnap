use crate::AppState;
use serde::{Deserialize, Serialize};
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

// ---------------------------------------------------------------------------
// 捕获控制栏（长截图 / 录屏）与长截图结果窗口
// ---------------------------------------------------------------------------

/// 捕获控制栏状态（供 bar.html 读取）。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BarState {
    pub mode: String,
    pub started_at_ms: u64,
    pub segments: u32,
    pub height: u32,
    pub done: Option<serde_json::Value>,
}

/// 把控制栏放在选区外、且仍处于屏幕内的位置。
fn bar_position(bounds: &crate::Bounds, width: f64, height: f64) -> (f64, f64) {
    let displays = crate::overlay::collect_displays();
    let cx = bounds.x + bounds.width as i32 / 2;
    let cy = bounds.y + bounds.height as i32 / 2;
    let disp = displays
        .iter()
        .find(|d| {
            cx >= d.x
                && cx < d.x + d.width as i32
                && cy >= d.y
                && cy < d.y + d.height as i32
        })
        .or_else(|| displays.first());
    let (dx, dy, dw, dh) = match disp {
        Some(d) => (d.x as f64, d.y as f64, d.width as f64, d.height as f64),
        None => (0.0, 0.0, 1920.0, 1080.0),
    };
    let bx = bounds.x as f64;
    let by = bounds.y as f64;
    let bw = bounds.width as f64;
    let bh = bounds.height as f64;

    let clamp_x = |x: f64| x.max(dx + 6.0).min((dx + dw - width - 6.0).max(dx + 6.0));

    // 1) 选区下方
    if by + bh + 12.0 + height <= dy + dh - 4.0 {
        return (clamp_x(bx + bw / 2.0 - width / 2.0), by + bh + 12.0);
    }
    // 2) 选区上方
    if by - 12.0 - height >= dy + 4.0 {
        return (clamp_x(bx + bw / 2.0 - width / 2.0), by - 12.0 - height);
    }
    // 3) 右侧
    if bx + bw + 12.0 + width <= dx + dw - 4.0 {
        let y = (by + bh / 2.0 - height / 2.0)
            .max(dy + 6.0)
            .min(dy + dh - height - 6.0);
        return (bx + bw + 12.0, y);
    }
    // 4) 左侧
    if bx - 12.0 - width >= dx + 4.0 {
        let y = (by + bh / 2.0 - height / 2.0)
            .max(dy + 6.0)
            .min(dy + dh - height - 6.0);
        return (bx - 12.0 - width, y);
    }
    // 5) 无外部空间：放在屏幕底部居中（会落在选区内部，属极端情形）
    (clamp_x(bx + bw / 2.0 - width / 2.0), dy + dh - height - 10.0)
}

/// 创建捕获控制栏窗口（长截图进度 / 录屏计时）。
pub fn show_capture_bar(
    app: &AppHandle,
    bounds: &crate::Bounds,
    width: f64,
) -> Result<(), String> {
    let height = 48.0;
    let (x, y) = bar_position(bounds, width, height);
    if let Some(existing) = app.get_webview_window("capture-bar") {
        let _ = existing.destroy();
    }
    let window = WebviewWindowBuilder::new(app, "capture-bar", WebviewUrl::App("bar.html".into()))
        .title("Xsnap 控制栏")
        .inner_size(width, height)
        .min_inner_size(width, height)
        .position(x, y)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .shadow(false)
        .transparent(true)
        .build()
        .map_err(|err| format!("创建控制栏失败: {err}"))?;
    // 显式再设一次尺寸（部分 Linux 环境初始 inner_size 会被内容最小高度撑大）。
    let _ = window.set_size(tauri::LogicalSize::new(width, height));
    Ok(())
}

/// 创建长截图结果窗口。
pub fn show_longcap_result(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("longcap-result") {
        let _ = window.destroy();
    }
    if let Err(err) = WebviewWindowBuilder::new(
        app,
        "longcap-result",
        WebviewUrl::App("longcap.html".into()),
    )
    .title("Xsnap 长截图")
    .inner_size(560.0, 720.0)
    .min_inner_size(380.0, 320.0)
    .center()
    .build()
    {
        eprintln!("[xsnap] 创建长截图结果窗口失败: {err}");
    }
}

/// 控制栏读取状态。
#[tauri::command]
pub fn bar_get_state(state: tauri::State<AppState>) -> BarState {
    state.bar.lock().unwrap().clone()
}

/// 关闭控制栏并清理状态。
#[tauri::command]
pub fn bar_close(app: AppHandle) {
    if let Some(window) = app.get_webview_window("capture-bar") {
        let _ = window.destroy();
    }
    let state = app.state::<AppState>();
    if state.recording.lock().unwrap().is_none() {
        *state.bar.lock().unwrap() = BarState::default();
    }
}

/// 在文件管理器中显示文件。
#[tauri::command]
pub fn open_in_folder(app: AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .reveal_item_in_dir(std::path::Path::new(&path))
        .map_err(|err| err.to_string())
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
