use crate::overlay::{collect_displays, SessionDisplay};
use crate::AppState;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

/// 待发送的设置页导航目标（托盘“检查更新”首次打开设置窗时，页面尚未注册监听）。
static PENDING_NAV_TAB: Mutex<Option<String>> = Mutex::new(None);

/// 发送并清空待处理的设置页导航事件。
fn flush_pending_navigate(app: &AppHandle) {
    let tab = PENDING_NAV_TAB.lock().unwrap().take();
    if let Some(tab) = tab {
        let _ = app.emit("xsnap:navigate", tab);
    }
}

/// 打开（或聚焦）设置窗口。
pub fn show_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    let app_on_load = app.clone();
    match WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("Xsnap 设置")
        .inner_size(980.0, 680.0)
        .min_inner_size(820.0, 580.0)
        .resizable(true)
        .center()
        .visible(false)
        .on_page_load(move |_window, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                let app_ready = app_on_load.clone();
                // settings.js 的 onNavigate 监听在异步 init 末尾才注册，加载完成后再稍等发送。
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(350));
                    flush_pending_navigate(&app_ready);
                });
            }
        })
        .build()
    {
        Ok(window) => {
            // Windows：设置窗口隐藏时不做 DWM 淡出动画，截图前隐藏后无需等待淡出完成，
            // 也避免半透明残影被截进画面。
            #[cfg(target_os = "windows")]
            crate::overlay::disable_window_transitions(&window);
            let _ = window.show();
            let _ = window.set_focus();
        }
        Err(err) => eprintln!("[xsnap] 创建设置窗口失败: {err}"),
    }
}

/// 打开设置页并导航到指定分栏；首次创建设置窗口时等页面加载完成后再发送导航事件。
pub fn open_settings_tab(app: &AppHandle, tab: &str) {
    *PENDING_NAV_TAB.lock().unwrap() = Some(tab.to_string());
    let existed = app.get_webview_window("settings").is_some();
    show_settings(app);
    if existed {
        // 已存在的窗口通常已完成初始化：立即发一次；再延迟兜底一次（窗口刚创建仍在加载时）。
        let _ = app.emit("xsnap:navigate", tab);
        let app_retry = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            flush_pending_navigate(&app_retry);
        });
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
    match WebviewWindowBuilder::new(app, "donate", WebviewUrl::App("donate.html".into()))
        .title("赞赏 Xsnap")
        .inner_size(640.0, 560.0)
        .resizable(false)
        .center()
        .visible(false)
        .build()
    {
        Ok(window) => {
            #[cfg(target_os = "windows")]
            crate::overlay::disable_window_transitions(&window);
            let _ = window.show();
            let _ = window.set_focus();
        }
        Err(err) => eprintln!("[xsnap] 创建赞赏窗口失败: {err}"),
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

/// 根据发起创建的覆盖层窗口物理位置/缩放，换算贴图窗口的物理像素几何。
/// Windows 混合 DPI 下前端 bounds 是逻辑坐标，直接用逻辑坐标造窗可能被 Tauri 换算到错误显示器。
#[cfg(target_os = "windows")]
fn pin_physical_geometry(
    window: &tauri::WebviewWindow,
    bounds: &PinBounds,
) -> Option<(i32, i32, u32, u32)> {
    let scale = window.scale_factor().ok()?;
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let origin = window.inner_position().ok()?;
    let logical_x = (origin.x as f64 / scale).round();
    let logical_y = (origin.y as f64 / scale).round();
    let px = origin.x + ((bounds.x - logical_x) * scale).round() as i32;
    let py = origin.y + ((bounds.y - logical_y) * scale).round() as i32;
    let pw = (bounds.width.max(1.0) * scale).round().max(1.0) as u32;
    let ph = (bounds.height.max(1.0) * scale).round().max(1.0) as u32;
    Some((px, py, pw, ph))
}

/// 创建置顶贴图窗口。
#[tauri::command]
pub async fn create_pin(
    app: AppHandle,
    window: tauri::WebviewWindow,
    data_url: String,
    bounds: PinBounds,
) -> Result<(), String> {
    eprintln!("[xsnap] create_pin 开始（调用窗口 {}）", window.label());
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
    #[cfg(target_os = "windows")]
    let physical = pin_physical_geometry(&window, &bounds);
    #[cfg(not(target_os = "windows"))]
    let physical: Option<(i32, i32, u32, u32)> = None;
    let _ = (&window, physical);
    match WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("pin.html".into()))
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
    {
        Ok(pin) => {
            #[cfg(target_os = "windows")]
            if let Some((px, py, pw, ph)) = physical {
                // 先按逻辑位置造窗，再按物理像素精确摆放到目标显示器。
                let _ = pin.set_position(tauri::PhysicalPosition::new(px, py));
                let _ = pin.set_size(tauri::PhysicalSize::new(pw, ph));
            }
            // 关闭贴图时移除图片缓存，避免大图 data URL 常驻内存。
            let app_cleanup = app.clone();
            let label_cleanup = label.clone();
            pin.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    if let Some(state) = app_cleanup.try_state::<AppState>() {
                        state.pin_images.lock().unwrap().remove(&label_cleanup);
                    }
                }
            });
            eprintln!("[xsnap] create_pin 完成：{label}");
            Ok(())
        }
        Err(err) => {
            state.pin_images.lock().unwrap().remove(&label);
            Err(err.to_string())
        }
    }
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

/// 覆盖层/贴图类请求携带的显示器提示。
/// Windows 混合 DPI 下各显示器逻辑坐标区间可能重叠，优先用会话中的显示器 id，其次 overlay 索引。
#[derive(Debug, Clone, Default)]
pub(crate) struct DisplayHint {
    pub index: Option<usize>,
    pub id: Option<String>,
}

/// 从 `overlay-<index>` 窗口 label 解析显示器索引。
pub(crate) fn overlay_index_from_window(window: &tauri::WebviewWindow) -> Option<usize> {
    window
        .label()
        .strip_prefix("overlay-")
        .and_then(|rest| rest.parse::<usize>().ok())
}

impl DisplayHint {
    /// 从发起命令的覆盖层窗口获取显示器提示：overlay 索引 + 当前会话对应显示器 id。
    pub(crate) fn from_window(app: &AppHandle, window: &tauri::WebviewWindow) -> Self {
        let index = overlay_index_from_window(window);
        let id = index.and_then(|idx| {
            let state = app.try_state::<AppState>()?;
            let guard = state.session.lock().unwrap();
            guard
                .as_ref()
                .and_then(|session| session.displays.get(idx).map(|display| display.id.clone()))
        });
        Self { index, id }
    }
}

/// 解析选区所在显示器索引：会话显示器 id → overlay 索引 → 逻辑中心命中 → 0。
pub(crate) fn resolve_display_index(
    displays: &[SessionDisplay],
    bounds: &crate::Bounds,
    hint: &DisplayHint,
) -> usize {
    if displays.is_empty() {
        return 0;
    }
    if let Some(id) = hint.id.as_deref() {
        if let Some(index) = displays
            .iter()
            .position(|display| display.id.as_str() == id)
        {
            return index;
        }
    }
    if let Some(index) = hint.index {
        if index < displays.len() {
            return index;
        }
    }
    let cx = bounds.x + bounds.width as i32 / 2;
    let cy = bounds.y + bounds.height as i32 / 2;
    displays
        .iter()
        .position(|display| {
            cx >= display.x
                && cx < display.x + display.width as i32
                && cy >= display.y
                && cy < display.y + display.height as i32
        })
        .unwrap_or(0)
}

/// 按显示器 id 匹配 xcap Monitor，避免过滤/排序差异导致索引错位。
#[allow(dead_code)]
pub(crate) fn monitor_for_display<'a>(
    monitors: &'a [xcap::Monitor],
    display: &SessionDisplay,
    fallback_index: usize,
) -> Option<&'a xcap::Monitor> {
    monitors
        .iter()
        .find(|monitor| {
            monitor
                .id()
                .map(|value| value.to_string() == display.id)
                .unwrap_or(false)
        })
        .or_else(|| monitors.get(fallback_index))
}

/// 把控制栏放在选区外、且仍处于屏幕内的位置（使用选中显示器的逻辑几何）。
fn bar_position(
    bounds: &crate::Bounds,
    width: f64,
    height: f64,
    display: Option<&SessionDisplay>,
) -> (f64, f64) {
    let (dx, dy, dw, dh) = match display {
        Some(display) => (
            display.x as f64,
            display.y as f64,
            display.width as f64,
            display.height as f64,
        ),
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
    hint: &DisplayHint,
) -> Result<(), String> {
    let height = 48.0;
    let displays = collect_displays();
    let display_index = resolve_display_index(&displays, bounds, hint);
    let display = displays.get(display_index);
    let (x, y) = bar_position(bounds, width, height, display);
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
    // Windows：按选中显示器的物理几何精确摆位/定尺，避免混合 DPI 逻辑坐标重叠。
    #[cfg(target_os = "windows")]
    if let Some(display) = display {
        let scale = if display.scale_factor.is_finite() && display.scale_factor > 0.0 {
            display.scale_factor
        } else {
            1.0
        };
        let physical_x = display.physical_x + ((x - display.x as f64) * scale).round() as i32;
        let physical_y = display.physical_y + ((y - display.y as f64) * scale).round() as i32;
        let physical_width = ((width * scale).round() as u32).max(1);
        let physical_height = ((height * scale).round() as u32).max(1);
        let _ = window.set_position(tauri::PhysicalPosition::new(physical_x, physical_y));
        let _ = window.set_size(tauri::PhysicalSize::new(physical_width, physical_height));
    }
    #[cfg(not(target_os = "windows"))]
    {
        // 显式再设一次尺寸（部分 Linux 环境初始 inner_size 会被内容最小高度撑大）。
        let _ = window.set_size(tauri::LogicalSize::new(width, height));
    }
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
    let state = app.state::<AppState>();
    // 控制栏被主动关闭时，确保后台采集任务也停下来。
    crate::stop_active_capture_jobs(&state);
    if let Some(window) = app.get_webview_window("capture-bar") {
        let _ = window.destroy();
    }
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
                open_settings_tab(app, "about");
            }
            "quit" => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.quitting.store(true, Ordering::SeqCst);
                    crate::stop_active_capture_jobs(&state);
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
