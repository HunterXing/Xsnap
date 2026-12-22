use crate::AppState;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

/// 显示器信息（坐标与尺寸为逻辑 DIP 单位，与 xcap 的返回一致）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDisplay {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub primary: bool,
}

/// 一次截图会话：预捕获的各显示器画面 + 覆盖层窗口列表。
pub struct CaptureSession {
    pub displays: Vec<SessionDisplay>,
    pub images: HashMap<String, String>,
    pub labels: Vec<String>,
    pub focus_label: Option<String>,
}

/// 查询当前所有显示器（xcap 返回逻辑坐标）。
pub fn collect_displays() -> Vec<SessionDisplay> {
    let monitors = match xcap::Monitor::all() {
        Ok(monitors) => monitors,
        Err(err) => {
            eprintln!("[xsnap] 枚举显示器失败: {err}");
            return Vec::new();
        }
    };
    monitors
        .iter()
        .enumerate()
        .filter_map(|(index, monitor)| {
            let width = monitor.width().unwrap_or(0);
            let height = monitor.height().unwrap_or(0);
            if width == 0 || height == 0 {
                return None;
            }
            Some(SessionDisplay {
                id: monitor
                    .id()
                    .map(|value| value.to_string())
                    .unwrap_or_else(|_| index.to_string()),
                x: monitor.x().unwrap_or(0),
                y: monitor.y().unwrap_or(0),
                width,
                height,
                scale_factor: monitor.scale_factor().map(|v| v as f64).unwrap_or(1.0),
                primary: monitor.is_primary().unwrap_or(index == 0),
            })
        })
        .collect()
}

/// 捕获单块显示器画面并编码为 PNG data URL。
fn capture_to_data_url(monitor: &xcap::Monitor) -> Result<String, String> {
    let image = monitor
        .capture_image()
        .map_err(|err| format!("截屏失败: {err}"))?;
    let mut buffer: Vec<u8> = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut buffer);
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|err| format!("PNG 编码失败: {err}"))?;
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&buffer)
    ))
}

/// 根据鼠标位置找出光标所在显示器索引。
fn cursor_display_index(displays: &[SessionDisplay]) -> usize {
    if let mouse_position::mouse_position::Mouse::Position { x, y } =
        mouse_position::mouse_position::Mouse::get_mouse_position()
    {
        for (index, display) in displays.iter().enumerate() {
            if x >= display.x
                && x < display.x + display.width as i32
                && y >= display.y
                && y < display.y + display.height as i32
            {
                return index;
            }
        }
    }
    0
}

/// 在阻塞线程中一次性捕获所有显示器（保证覆盖层窗口不进入画面）。
fn capture_session_data() -> Option<CaptureSession> {
    let monitors = match xcap::Monitor::all() {
        Ok(monitors) => monitors,
        Err(err) => {
            eprintln!("[xsnap] 枚举显示器失败: {err}");
            return None;
        }
    };
    let mut displays: Vec<SessionDisplay> = Vec::new();
    let mut images: HashMap<String, String> = HashMap::new();
    let mut labels: Vec<String> = Vec::new();
    for (index, monitor) in monitors.iter().enumerate() {
        let width = monitor.width().unwrap_or(0);
        let height = monitor.height().unwrap_or(0);
        if width == 0 || height == 0 {
            continue;
        }
        match capture_to_data_url(monitor) {
            Ok(data_url) => {
                let id = monitor
                    .id()
                    .map(|value| value.to_string())
                    .unwrap_or_else(|_| index.to_string());
                let label = format!("overlay-{}", displays.len());
                displays.push(SessionDisplay {
                    id: id.clone(),
                    x: monitor.x().unwrap_or(0),
                    y: monitor.y().unwrap_or(0),
                    width,
                    height,
                    scale_factor: monitor.scale_factor().map(|v| v as f64).unwrap_or(1.0),
                    primary: monitor.is_primary().unwrap_or(index == 0),
                });
                images.insert(id, data_url);
                labels.push(label);
            }
            Err(err) => eprintln!("[xsnap] 捕获显示器 {index} 失败: {err}"),
        }
    }
    if displays.is_empty() {
        return None;
    }
    let focus_index = cursor_display_index(&displays);
    let focus_label = labels.get(focus_index).cloned();
    Some(CaptureSession {
        displays,
        images,
        labels,
        focus_label,
    })
}

/// 在 Rust 侧为每个显示器创建覆盖层窗口（不可见，等页面 ready 后再显示）。
fn create_overlay_windows(app: &AppHandle) {
    let state = app.state::<AppState>();
    let displays = {
        let guard = state.session.lock().unwrap();
        match guard.as_ref() {
            Some(session) => session.displays.clone(),
            None => return,
        }
    };
    for (index, display) in displays.iter().enumerate() {
        let label = format!("overlay-{index}");
        if app.get_webview_window(&label).is_some() {
            continue;
        }
        let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("overlay.html".into()))
            .title("Xsnap")
            .position(display.x as f64, display.y as f64)
            .inner_size(display.width as f64, display.height as f64)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .focused(false)
            .visible(false)
            .shadow(false);
        if let Err(err) = builder.build() {
            eprintln!("[xsnap] 创建覆盖层 {label} 失败: {err}");
        }
    }
}

/// 关闭当前截图会话的全部覆盖层窗口。
pub fn finish_session_inner(app: &AppHandle) {
    let state = app.state::<AppState>();
    let labels: Vec<String> = {
        let mut guard = state.session.lock().unwrap();
        guard.take().map(|session| session.labels).unwrap_or_default()
    };
    for label in labels {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.destroy();
        }
    }
}

/// 触发一次截图：先隐藏自身窗口 → 预捕获所有显示器 → 创建覆盖层窗口。
pub fn start_capture(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        finish_session_inner(&app);
        if let Some(state) = app.try_state::<AppState>() {
            state.hidden_main_windows.lock().unwrap().clear();
            for label in ["settings", "donate"] {
                if let Some(window) = app.get_webview_window(label) {
                    if window.is_visible().unwrap_or(false) {
                        state
                            .hidden_main_windows
                            .lock()
                            .unwrap()
                            .push(label.to_string());
                    }
                    let _ = window.hide();
                }
            }
        }
        // 等待窗口管理器真正隐藏自身窗口，避免把设置/赞赏窗口截进画面。
        let mut waited = 0u32;
        for _ in 0..20 {
            let still_visible = ["settings", "donate"].iter().any(|label| {
                app.get_webview_window(label)
                    .and_then(|window| window.is_visible().ok())
                    .unwrap_or(false)
            });
            if !still_visible {
                break;
            }
            waited += 1;
            let _ = tauri::async_runtime::spawn_blocking(|| {
                std::thread::sleep(std::time::Duration::from_millis(80));
            })
            .await;
        }
        // 给窗口管理器和合成器一点时间真正完成隐藏窗口的 unmap 与重绘，避免截到自己。
        let _ = tauri::async_runtime::spawn_blocking(|| {
            std::thread::sleep(std::time::Duration::from_millis(450));
        })
        .await;

        let captured = tauri::async_runtime::spawn_blocking(capture_session_data).await;
        let session = match captured {
            Ok(Some(session)) => session,
            _ => {
                eprintln!("[xsnap] 未能捕获任何显示器画面");
                return;
            }
        };
        {
            let state = app.state::<AppState>();
            *state.session.lock().unwrap() = Some(session);
        }
        let app_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            create_overlay_windows(&app_main);
        });
    });
}

// ---------------------------------------------------------------------------
// 供覆盖层页面调用的命令
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_displays(state: State<AppState>) -> Vec<SessionDisplay> {
    if let Some(session) = state.session.lock().unwrap().as_ref() {
        return session.displays.clone();
    }
    collect_displays()
}

#[tauri::command]
pub fn get_capture_image(state: State<AppState>, display_id: String) -> Option<String> {
    state
        .session
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|session| session.images.get(&display_id).cloned())
}

#[tauri::command]
pub fn overlay_ready(app: AppHandle, window: tauri::WebviewWindow) -> Result<(), String> {
    let label = window.label().to_string();
    let focus_label = {
        let state = app.state::<AppState>();
        let guard = state.session.lock().unwrap();
        guard.as_ref().and_then(|session| session.focus_label.clone())
    };
    let _ = window.show();
    if focus_label.as_deref() == Some(label.as_str()) || focus_label.is_none() {
        let _ = window.set_focus();
    }
    let _ = app.emit("xsnap:overlay-ready", &label);
    Ok(())
}

/// 恢复在截图开始时被隐藏的主窗口（设置 / 赞赏）。
pub fn restore_main_windows(app: &AppHandle) {
    let state = app.state::<AppState>();
    let labels: Vec<String> = {
        let mut guard = state.hidden_main_windows.lock().unwrap();
        guard.drain(..).collect()
    };
    for label in labels {
        match label.as_str() {
            "settings" => crate::windows::show_settings(app),
            "donate" => crate::windows::show_donate(app),
            _ => {}
        }
    }
}

#[tauri::command]
pub fn finish_session(app: AppHandle) {
    finish_session_inner(&app);
    restore_main_windows(&app);
}

#[tauri::command]
pub fn start_capture_command(app: AppHandle) {
    start_capture(&app);
}
