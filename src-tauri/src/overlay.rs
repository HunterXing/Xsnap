use crate::AppState;
use base64::Engine;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{imageops, ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

/// 显示器信息。
///
/// `x/y/width/height` 统一为逻辑 DIP 单位（覆盖层窗口与前端画布都用它）。
/// 注意：xcap 在 Windows 上返回的是物理像素（EnumDisplaySettings），
/// 而 macOS/Linux 返回的已经是逻辑单位；因此构造时必须把 Windows 的物理值
/// 除以 scale_factor 归一化，否则高 DPI 下覆盖层窗口会被放大/错位。
/// `physical_*` 保留原始物理坐标，仅 Windows 窗口定位与鼠标命中测试使用。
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
    #[serde(skip)]
    pub physical_x: i32,
    #[serde(skip)]
    pub physical_y: i32,
    #[serde(skip)]
    pub physical_width: u32,
    #[serde(skip)]
    pub physical_height: u32,
}

/// 一次截图会话：预捕获的各显示器画面 + 覆盖层窗口列表。
pub struct CaptureSession {
    pub displays: Vec<SessionDisplay>,
    pub images: HashMap<String, String>,
    pub labels: Vec<String>,
    pub focus_label: Option<String>,
}

/// 将 xcap 返回的原始显示器尺寸归一化为逻辑 DIP。
/// Windows 上 xcap 返回物理像素；其它平台本来就是逻辑单位，保持不变。
fn normalize_monitor_geometry(
    raw_x: i32,
    raw_y: i32,
    raw_width: u32,
    raw_height: u32,
    scale: f64,
) -> (i32, i32, u32, u32) {
    normalize_monitor_geometry_for(
        raw_x,
        raw_y,
        raw_width,
        raw_height,
        scale,
        cfg!(target_os = "windows"),
    )
}

/// 可测试的归一化实现：`raw_is_physical` 为真时按缩放比换算为逻辑 DIP。
fn normalize_monitor_geometry_for(
    raw_x: i32,
    raw_y: i32,
    raw_width: u32,
    raw_height: u32,
    scale: f64,
    raw_is_physical: bool,
) -> (i32, i32, u32, u32) {
    if !raw_is_physical {
        return (raw_x, raw_y, raw_width, raw_height);
    }
    let factor = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let x = (raw_x as f64 / factor).round() as i32;
    let y = (raw_y as f64 / factor).round() as i32;
    let width = ((raw_width as f64 / factor).round() as u32).max(1);
    let height = ((raw_height as f64 / factor).round() as u32).max(1);
    (x, y, width, height)
}

/// 从 xcap Monitor 生成统一的 SessionDisplay；尺寸非法时返回 None。
fn display_from_monitor(monitor: &xcap::Monitor, index: usize) -> Option<SessionDisplay> {
    let raw_width = monitor.width().unwrap_or(0);
    let raw_height = monitor.height().unwrap_or(0);
    if raw_width == 0 || raw_height == 0 {
        return None;
    }
    let raw_x = monitor.x().unwrap_or(0);
    let raw_y = monitor.y().unwrap_or(0);
    let scale = monitor
        .scale_factor()
        .map(|v| v as f64)
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0);
    let (x, y, width, height) = normalize_monitor_geometry(raw_x, raw_y, raw_width, raw_height, scale);
    Some(SessionDisplay {
        id: monitor
            .id()
            .map(|value| value.to_string())
            .unwrap_or_else(|_| index.to_string()),
        x,
        y,
        width,
        height,
        scale_factor: scale,
        primary: monitor.is_primary().unwrap_or(index == 0),
        physical_x: raw_x,
        physical_y: raw_y,
        physical_width: raw_width,
        physical_height: raw_height,
    })
}

/// 查询当前所有显示器（坐标与尺寸统一为逻辑 DIP）。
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
        .filter_map(|(index, monitor)| display_from_monitor(monitor, index))
        .collect()
}

/// 捕获单块显示器画面并编码为 PNG data URL。
fn capture_to_data_url(monitor: &xcap::Monitor) -> Result<String, String> {
    let started = std::time::Instant::now();
    let image = monitor
        .capture_image()
        .map_err(|err| format!("截屏失败: {err}"))?;
    let capture_ms = started.elapsed().as_millis();
    // 截图只作为覆盖层底图，用 Fast + Sub 过滤编码：无损像素不变，Windows 上比默认
    // Balanced/Adaptive 快 5 倍左右（1080p ~38ms→~7ms，4K ~164ms→~28ms），显著缩短唤起延迟。
    let mut buffer: Vec<u8> = Vec::new();
    let encode_started = std::time::Instant::now();
    PngEncoder::new_with_quality(
        &mut buffer,
        CompressionType::Fast,
        FilterType::Sub,
    )
    .write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgba8,
    )
        .map_err(|err| format!("PNG 编码失败: {err}"))?;
    let encode_ms = encode_started.elapsed().as_millis();
    // 一次性拼出 data URL：按 base64 展开长度预分配，省掉 encode() 的中间串再被 format!
    // 复制一遍（1080p 约 2–5MB 的无谓搬运与峰值分配）。
    let base64_started = std::time::Instant::now();
    const PREFIX: &str = "data:image/png;base64,";
    let mut out = String::with_capacity(PREFIX.len() + buffer.len().div_ceil(3) * 4);
    out.push_str(PREFIX);
    base64::engine::general_purpose::STANDARD.encode_string(&buffer, &mut out);
    let base64_ms = base64_started.elapsed().as_millis();
    eprintln!(
        "[xsnap] 抓屏分段耗时：抓取 {capture_ms} ms · PNG 编码 {encode_ms} ms · base64 {base64_ms} ms（{}x{}，{} 字节 PNG）",
        image.width(),
        image.height(),
        buffer.len()
    );
    Ok(out)
}

/// 截取选区（逻辑 DIP）在指定显示器画面中的对应区域。
///
/// 长截图/录屏每帧只需要选区范围：优先调用 xcap 的 `capture_region` 只抓选区，
/// 在 4K/多屏下避免每次都整屏 BitBlt + 裁剪；平台坐标单位不一致或越界时回退整屏抓取再裁剪。
pub fn capture_selection_image(
    monitor: &xcap::Monitor,
    display: &SessionDisplay,
    bounds: &crate::Bounds,
) -> Result<RgbaImage, String> {
    // Windows：capture_region 使用显示器内物理像素；macOS：逻辑点；
    // Linux：仅当缩放为 1 时坐标与校验范围一致（HiDPI 下回退整屏裁剪）。
    #[cfg(target_os = "macos")]
    let region_scale = 1.0;
    #[cfg(target_os = "linux")]
    let region_scale = if (display.scale_factor - 1.0).abs() < 0.01 {
        1.0
    } else {
        0.0
    };
    #[cfg(target_os = "windows")]
    let region_scale = if display.scale_factor.is_finite() && display.scale_factor > 0.0 {
        display.scale_factor
    } else {
        1.0
    };
    if region_scale > 0.0 {
        let rel_x = (((bounds.x - display.x) as f64) * region_scale).round().max(0.0) as u32;
        let rel_y = (((bounds.y - display.y) as f64) * region_scale).round().max(0.0) as u32;
        let rel_w = ((bounds.width as f64) * region_scale).round().max(1.0) as u32;
        let rel_h = ((bounds.height as f64) * region_scale).round().max(1.0) as u32;
        if let (Ok(monitor_w), Ok(monitor_h)) = (monitor.width(), monitor.height()) {
            if monitor_w > 0 && monitor_h > 0 {
                let crop_w = rel_w.min(monitor_w);
                let crop_h = rel_h.min(monitor_h);
                let crop_x = rel_x.min(monitor_w.saturating_sub(crop_w));
                let crop_y = rel_y.min(monitor_h.saturating_sub(crop_h));
                if let Ok(image) = monitor.capture_region(crop_x, crop_y, crop_w, crop_h) {
                    if image.width() > 0 && image.height() > 0 {
                        return Ok(image);
                    }
                }
            }
        }
    }

    // 回退：整屏抓取后按实际像素比例裁剪。
    let image = monitor
        .capture_image()
        .map_err(|err| format!("截屏失败: {err}"))?;
    let rx = image.width() as f64 / display.width.max(1) as f64;
    let ry = image.height() as f64 / display.height.max(1) as f64;
    let x = (((bounds.x - display.x) as f64) * rx).round().max(0.0) as u32;
    let y = (((bounds.y - display.y) as f64) * ry).round().max(0.0) as u32;
    let w = ((bounds.width as f64) * rx).round().max(1.0) as u32;
    let h = ((bounds.height as f64) * ry).round().max(1.0) as u32;
    let x = x.min(image.width().saturating_sub(1));
    let y = y.min(image.height().saturating_sub(1));
    let w = w.min(image.width() - x).max(1);
    let h = h.min(image.height() - y).max(1);
    Ok(imageops::crop_imm(&image, x, y, w, h).to_image())
}

/// Windows：关闭覆盖层窗口的 DWM 过渡动画。
/// 实测不关闭时窗口虽然已 visible，但会从透明交叉淡入约 200-250ms，
/// 用户感知的“按快捷键到覆盖层出现”明显变慢；关闭后首帧即完整暗化。
#[cfg(target_os = "windows")]
pub(crate) fn disable_window_transitions(window: &tauri::WebviewWindow) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut core::ffi::c_void,
            dw_attribute: u32,
            pv_attribute: *const core::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }
    if let Ok(hwnd) = window.hwnd() {
        let force_disable: i32 = 1;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd.0,
                3, // DWMWA_TRANSITIONS_FORCEDISABLED
                &force_disable as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
}

/// 根据鼠标位置找出光标所在显示器索引。
fn cursor_display_index(displays: &[SessionDisplay]) -> usize {
    if let mouse_position::mouse_position::Mouse::Position { x, y } =
        mouse_position::mouse_position::Mouse::get_mouse_position()
    {
        for (index, display) in displays.iter().enumerate() {
            // Windows 上鼠标坐标是物理像素（GetCursorPos），必须与物理显示器范围比较。
            #[cfg(target_os = "windows")]
            let hit = x >= display.physical_x
                && x < display.physical_x + display.physical_width as i32
                && y >= display.physical_y
                && y < display.physical_y + display.physical_height as i32;
            #[cfg(not(target_os = "windows"))]
            let hit = x >= display.x
                && x < display.x + display.width as i32
                && y >= display.y
                && y < display.y + display.height as i32;
            if hit {
                return index;
            }
        }
    }
    0
}

/// 在阻塞线程中一次性捕获所有显示器（保证覆盖层窗口不进入画面）。
fn capture_session_data() -> Option<CaptureSession> {
    let started = std::time::Instant::now();
    let monitors = match xcap::Monitor::all() {
        Ok(monitors) => monitors,
        Err(err) => {
            eprintln!("[xsnap] 枚举显示器失败: {err}");
            return None;
        }
    };
    let enumerate_ms = started.elapsed().as_millis();
    // 保留全部显示器用于 overlay-<index> → monitors[index] 的映射与后续坐标换算。
    let mut entries: Vec<(SessionDisplay, &xcap::Monitor)> = Vec::new();
    for (index, monitor) in monitors.iter().enumerate() {
        if let Some(display) = display_from_monitor(monitor, index) {
            entries.push((display, monitor));
        }
    }
    if entries.is_empty() {
        return None;
    }
    let displays: Vec<SessionDisplay> = entries.iter().map(|(display, _)| display.clone()).collect();
    // 只覆盖鼠标所在的那块屏幕：只捕获该显示器画面，也只显示该显示器对应的覆盖层。
    let focus_index = cursor_display_index(&displays);
    let (selected_display, selected_monitor) = &entries[focus_index];
    let data_url = match capture_to_data_url(selected_monitor) {
        Ok(data_url) => data_url,
        Err(err) => {
            eprintln!("[xsnap] 捕获显示器 {focus_index} 失败: {err}");
            return None;
        }
    };
    let mut images: HashMap<String, String> = HashMap::new();
    images.insert(selected_display.id.clone(), data_url);
    let label = format!("overlay-{focus_index}");
    let labels = vec![label.clone()];
    eprintln!(
        "[xsnap] 预捕获完成：总计 {} ms（枚举显示器 {enumerate_ms} ms），显示器 {} 个",
        started.elapsed().as_millis(),
        displays.len()
    );
    Some(CaptureSession {
        displays,
        images,
        labels,
        focus_label: Some(label),
    })
}

/// 把覆盖层窗口摆到指定显示器并匹配其物理/逻辑尺寸。
fn apply_overlay_geometry(window: &tauri::WebviewWindow, display: &SessionDisplay) {
    #[cfg(target_os = "windows")]
    {
        // Windows 上直接按物理像素精确摆放，避免混合 DPI / 多显示器时逻辑坐标换算偏移。
        let _ = window.set_position(tauri::PhysicalPosition::new(
            display.physical_x,
            display.physical_y,
        ));
        let _ = window.set_size(tauri::PhysicalSize::new(
            display.physical_width,
            display.physical_height,
        ));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window.set_position(tauri::LogicalPosition::new(
            display.x as f64,
            display.y as f64,
        ));
        let _ = window.set_size(tauri::LogicalSize::new(
            display.width as f64,
            display.height as f64,
        ));
    }
}

/// 在 Rust 侧为每个显示器准备覆盖层窗口（不可见，等页面 ready 后再显示）。
/// 正常关闭的覆盖层窗口会被隐藏保留，下一次截图直接复用并 reload 页面，
/// 省去 Windows 上最耗时的 WebView2 窗口创建/初始化（约 250ms）。
fn create_overlay_windows(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (displays, labels) = {
        let guard = state.session.lock().unwrap();
        match guard.as_ref() {
            Some(session) => (session.displays.clone(), session.labels.clone()),
            None => return,
        }
    };
    let desired = displays.len();
    // 显示器数量减少/顺序变化时销毁越界的覆盖层窗口；其它显示器的预热窗口保持隐藏待复用。
    for (label, window) in app.webview_windows() {
        if let Some(rest) = label.strip_prefix("overlay-") {
            let stale = rest.parse::<usize>().map(|index| index >= desired).unwrap_or(true);
            if stale {
                let _ = window.destroy();
            }
        }
    }
    // 只处理本次会话选中的显示器（鼠标所在屏幕），其余屏幕不显示遮罩。
    for label in labels {
        let Some(index) = label
            .strip_prefix("overlay-")
            .and_then(|rest| rest.parse::<usize>().ok())
        else {
            continue;
        };
        let Some(display) = displays.get(index) else {
            eprintln!("[xsnap] 覆盖层 {label} 对应的显示器索引 {index} 无效");
            continue;
        };
        if let Some(existing) = app.get_webview_window(&label) {
            // 复用隐藏的覆盖层窗口：先摆正几何，再 reload 页面以清空旧选区/标注/画布状态。
            let _ = existing.hide();
            apply_overlay_geometry(&existing, display);
            #[cfg(target_os = "windows")]
            disable_window_transitions(&existing);
            // 统一导航到 overlay.html：普通复用窗口是重新加载，预热窗口（prewarm.html）是首次加载。
            let navigated = existing
                .url()
                .ok()
                .map(|mut url| {
                    url.set_path("/overlay.html");
                    url.set_query(None);
                    url.set_fragment(None);
                    existing.navigate(url).is_ok()
                })
                .unwrap_or(false);
            if navigated {
                eprintln!("[xsnap] 复用覆盖层窗口 {label}");
                continue;
            }
            // 导航失败：销毁后走重新创建路径（极少数异常情况）。
            let _ = existing.destroy();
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
        match builder.build() {
            Ok(window) => {
                apply_overlay_geometry(&window, display);
                eprintln!("[xsnap] 创建覆盖层窗口 {label}");
            }
            Err(err) => eprintln!("[xsnap] 创建覆盖层 {label} 失败: {err}"),
        }
    }
}

/// 后台预热：按当前显示器预先创建隐藏的覆盖层窗口并加载空白页面，
/// 初始化 WebView2 运行时；首次截图时只需导航到 overlay.html，显著缩短冷启动唤起耗时。
pub fn prewarm_overlay_windows(app: &AppHandle) {
    if app
        .try_state::<AppState>()
        .map(|state| state.session.lock().unwrap().is_some())
        .unwrap_or(false)
    {
        return;
    }
    let displays = collect_displays();
    if displays.is_empty() {
        return;
    }
    for (index, display) in displays.iter().enumerate() {
        let label = format!("overlay-{index}");
        if app.get_webview_window(&label).is_some() {
            continue;
        }
        let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("prewarm.html".into()))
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
        match builder.build() {
            Ok(window) => {
                apply_overlay_geometry(&window, display);
                #[cfg(target_os = "windows")]
                disable_window_transitions(&window);
                eprintln!("[xsnap] 预热覆盖层窗口 {label}");
            }
            Err(err) => eprintln!("[xsnap] 预热覆盖层 {label} 失败: {err}"),
        }
    }
}

/// 关闭当前截图会话的全部覆盖层窗口。
pub fn finish_session_inner(app: &AppHandle) {
    let state = app.state::<AppState>();
    let session_labels: Vec<String> = {
        let mut guard = state.session.lock().unwrap();
        guard.take().map(|session| session.labels).unwrap_or_default()
    };
    let mut labels: Vec<String> = session_labels;
    // 同时清理所有遗留 overlay-* 窗口：会话可能已被并发/异常流程清空，
    // 只按 session.labels 销毁会留下无法关闭的全屏置顶窗口（Windows 上只能重启）。
    for (label, _) in app.webview_windows() {
        if label.starts_with("overlay-") && !labels.contains(&label) {
            labels.push(label);
        }
    }
    for label in labels {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.destroy();
        }
    }
}

/// 软关闭当前会话：隐藏所有覆盖层窗口但保留 WebView（供下一次截图复用），
/// 同时清空会话数据（截图大图与窗口列表），避免隐藏窗口继续占用会话内存。
pub fn hide_session_windows(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut labels: Vec<String> = {
        let mut guard = state.session.lock().unwrap();
        guard.take().map(|session| session.labels).unwrap_or_default()
    };
    for (label, _) in app.webview_windows() {
        if label.starts_with("overlay-") && !labels.contains(&label) {
            labels.push(label);
        }
    }
    for label in labels {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.hide();
        }
    }
}

/// 带代际校验的会话清理：只有当前最新的截图请求才能关闭旧会话/窗口，
/// 避免快速重复触发截图时旧任务把新任务的覆盖层误销毁。
fn finish_session_for_generation(app: &AppHandle, generation: u64) {
    let current = app
        .try_state::<AppState>()
        .map(|state| state.capture_generation.load(Ordering::SeqCst) == generation)
        .unwrap_or(false);
    if !current {
        return;
    }
    // 仅当上一轮仍有活动会话（快速重复触发/异常残留）时硬销毁全部覆盖层；
    // 正常已软关闭的隐藏窗口保留给下一次截图直接复用。
    let had_active_session = app
        .try_state::<AppState>()
        .map(|state| state.session.lock().unwrap().is_some())
        .unwrap_or(false);
    if had_active_session {
        finish_session_inner(app);
    }
}

/// 触发一次截图：先隐藏自身窗口 → 预捕获所有显示器 → 创建覆盖层窗口。
pub fn start_capture(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let generation = match app.try_state::<AppState>() {
            Some(state) => {
                state.overlay_ready_seen.store(false, Ordering::SeqCst);
                state.capture_started_ms.store(crate::now_ms(), Ordering::SeqCst);
                state.capture_generation.fetch_add(1, Ordering::SeqCst) + 1
            }
            None => return,
        };
        let is_current = |app: &AppHandle| -> bool {
            app.try_state::<AppState>()
                .map(|state| state.capture_generation.load(Ordering::SeqCst) == generation)
                .unwrap_or(false)
        };
        finish_session_for_generation(&app, generation);
        // 延迟截图：先给用户留出展开菜单/摆好窗口的时间，再隐藏主窗口并抓屏。
        let delay_secs = app
            .try_state::<AppState>()
            .map(|state| state.settings.lock().unwrap().capture_delay)
            .unwrap_or(0);
        if delay_secs > 0 {
            eprintln!("[xsnap] 延迟截图：等待 {delay_secs} 秒后抓屏");
            let wait_ms = delay_secs as u64 * 1000;
            let _ = tauri::async_runtime::spawn_blocking(move || {
                std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            })
            .await;
            if !is_current(&app) {
                return;
            }
            // 延迟不计入唤起耗时统计（抓屏分段计时只看真正抓取的那一段）。
            if let Some(state) = app.try_state::<AppState>() {
                state.capture_started_ms.store(crate::now_ms(), Ordering::SeqCst);
            }
        }
        let mut hid_any_window = false;
        if let Some(state) = app.try_state::<AppState>() {
            // 不要 clear：上一轮并发被取代时可能还有待恢复的主窗口，需保留到本次结束统一恢复。
            for label in ["settings", "donate"] {
                if let Some(window) = app.get_webview_window(label) {
                    if window.is_visible().unwrap_or(false) {
                        let mut hidden = state.hidden_main_windows.lock().unwrap();
                        if !hidden.iter().any(|item| item == label) {
                            hidden.push(label.to_string());
                        }
                        drop(hidden);
                        hid_any_window = true;
                    }
                    let _ = window.hide();
                }
            }
        }
        if !is_current(&app) {
            return;
        }
        // 仅当确实隐藏了主窗口时才等待合成器完成重绘，避免把设置/赞赏窗口截进画面；
        // 普通热键截图（设置页未打开）直接跳过等待，显著降低唤起延迟。
        if hid_any_window {
            for _ in 0..20 {
                let still_visible = ["settings", "donate"].iter().any(|label| {
                    app.get_webview_window(label)
                        .and_then(|window| window.is_visible().ok())
                        .unwrap_or(false)
                });
                if !still_visible {
                    break;
                }
                let _ = tauri::async_runtime::spawn_blocking(|| {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                })
                .await;
            }
            // Windows：设置/赞赏窗口已禁用 DWM 过渡动画，隐藏后只需等一个合成帧（~50ms）
            // 即可安全截图；未隐藏主窗口的热键截图不受此等待影响。
            let settle_ms = if cfg!(target_os = "windows") { 50 } else { 320 };
            let _ = tauri::async_runtime::spawn_blocking(move || {
                std::thread::sleep(std::time::Duration::from_millis(settle_ms));
            })
            .await;
        }

        let captured = tauri::async_runtime::spawn_blocking(capture_session_data).await;
        if !is_current(&app) {
            return;
        }
        if let Some(state) = app.try_state::<AppState>() {
            let elapsed = crate::now_ms().saturating_sub(state.capture_started_ms.load(Ordering::SeqCst));
            eprintln!("[xsnap] 预捕获阶段结束：启动后 {elapsed} ms");
        }
        let session = match captured {
            Ok(Some(session)) => session,
            _ => {
                eprintln!("[xsnap] 未能捕获任何显示器画面");
                restore_main_windows(&app);
                crate::show_capture_failure(&app);
                return;
            }
        };
        {
            let state = app.state::<AppState>();
            let mut guard = state.session.lock().unwrap();
            if state.capture_generation.load(Ordering::SeqCst) != generation {
                return;
            }
            *guard = Some(session);
        }
        let app_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            create_overlay_windows(&app_main);
        });
        #[cfg(target_os = "windows")]
        spawn_escape_fallback(app.clone(), generation);

        // 看门狗：若覆盖层页面在 8 秒内没有完成首帧/焦点则兜底关闭，避免留下不可见的“僵尸会话”。
        let app_watch = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = tauri::async_runtime::spawn_blocking(|| {
                std::thread::sleep(std::time::Duration::from_millis(8000));
            })
            .await;
            let Some(state) = app_watch.try_state::<AppState>() else {
                return;
            };
            if state.capture_generation.load(Ordering::SeqCst) != generation {
                return;
            }
            if !state.overlay_ready_seen.load(Ordering::SeqCst) {
                eprintln!("[xsnap] 覆盖层 8 秒内未就绪，自动结束本次截图会话");
                finish_session_for_generation(&app_watch, generation);
                restore_main_windows(&app_watch);
            }
        });
    });
}

/// Windows 兜底：覆盖层未被聚焦时（如前台锁拦截、焦点被其他窗口抢走），
/// 即使页面收不到 keydown，也轮询全局 Esc 键状态并结束截图，避免全屏置顶窗口困住用户。
#[cfg(target_os = "windows")]
fn spawn_escape_fallback(app: AppHandle, generation: u64) {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
    }
    const VK_ESCAPE: i32 = 0x1B;
    let session_active = move |app: &AppHandle| -> bool {
        app.try_state::<AppState>()
            .map(|state| {
                state.capture_generation.load(Ordering::SeqCst) == generation
                    && state.session.lock().unwrap().is_some()
            })
            .unwrap_or(false)
    };
    std::thread::spawn(move || {
        // 如果用户仍按着触发前的 Esc，先等它松开，避免新覆盖层刚出现就被误关。
        while unsafe { GetAsyncKeyState(VK_ESCAPE) } < 0 {
            if !session_active(&app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        loop {
            if !session_active(&app) {
                return;
            }
            let state = match app.try_state::<AppState>() {
                Some(state) => state,
                None => return,
            };
            let dialog_open = state.dialog_open.load(Ordering::SeqCst);
            let heartbeat_stale = {
                let last = state.overlay_heartbeat_ms.load(Ordering::SeqCst);
                last == 0 || crate::now_ms().saturating_sub(last) > 1500
            };
            let labels: Vec<String> = state
                .session
                .lock()
                .unwrap()
                .as_ref()
                .map(|session| session.labels.clone())
                .unwrap_or_default();
            let any_focused = labels.iter().any(|label| {
                app.get_webview_window(label)
                    .and_then(|window| window.is_focused().ok())
                    .unwrap_or(false)
            });
            // 未聚焦 或 页面已卡死（心跳超时）时，Esc 由 Rust 兜底结束截图。
            if !dialog_open
                && (!any_focused || heartbeat_stale)
                && unsafe { GetAsyncKeyState(VK_ESCAPE) } < 0
            {
                // 页面可能刚好先处理了 Esc（finish_session 已软关闭）：再次确认会话仍在，
                // 避免重复关闭甚至误销毁保留复用的隐藏覆盖层窗口。
                if !session_active(&app) {
                    return;
                }
                eprintln!("[xsnap] 覆盖层未聚焦或页面无响应时检测到 Esc，兜底结束截图");
                let app_background = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let has_session = app_background
                        .try_state::<AppState>()
                        .map(|state| state.session.lock().unwrap().is_some())
                        .unwrap_or(false);
                    if has_session {
                        hide_session_windows(&app_background);
                        restore_main_windows(&app_background);
                    }
                });
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(35));
        }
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
    let (focus_label, first_ready, elapsed_ms) = {
        let state = app.state::<AppState>();
        state.overlay_heartbeat_ms.store(crate::now_ms(), Ordering::SeqCst);
        let started = state.capture_started_ms.load(Ordering::SeqCst);
        let elapsed_ms = crate::now_ms().saturating_sub(started);
        let guard = state.session.lock().unwrap();
        let belongs = guard
            .as_ref()
            .map(|session| session.labels.iter().any(|item| item == &label))
            .unwrap_or(false);
        if !belongs {
            // 会话已结束或已换代：迟到页面不应再把旧覆盖层显示出来；隐藏而非销毁，
            // 保留窗口供下一次截图复用（并避免取消中的截图把可复用窗口误删）。
            drop(guard);
            let _ = window.hide();
            return Ok(());
        }
        let first_ready = !state.overlay_ready_seen.swap(true, Ordering::SeqCst);
        (
            guard.as_ref().and_then(|session| session.focus_label.clone()),
            first_ready,
            elapsed_ms,
        )
    };
    if first_ready {
        eprintln!("[xsnap] 覆盖层就绪：{elapsed_ms} ms（{label}）");
    }
    #[cfg(target_os = "windows")]
    disable_window_transitions(&window);
    let _ = window.show();
    let _ = window.set_always_on_top(true);
    // 所有覆盖层窗口都会 show；Windows 上 show 可能让最后就绪的窗口抢到焦点。
    // 因此每次都把焦点重新交给“鼠标所在显示器”的覆盖层，保证键盘（Esc/Enter/快捷键）可用。
    let target_label = focus_label.clone().unwrap_or_else(|| label.clone());
    let mut focused_window = None;
    if let Some(target) = app.get_webview_window(&target_label) {
        if target.is_visible().unwrap_or(false) {
            let _ = target.set_focus();
            focused_window = Some(target);
        }
    }
    if focused_window.is_none() {
        let _ = window.set_focus();
    }
    // 前台锁偶发拦截时，稍后再补一次焦点（仅 Windows 需要）。
    #[cfg(target_os = "windows")]
    {
        let app_retry = app.clone();
        let app_retry_inner = app.clone();
        let retry_label = target_label.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(90));
            let _ = app_retry.run_on_main_thread(move || {
                // 用户可能已经点击了另一块屏幕的覆盖层或其它窗口：只要已有覆盖层获得焦点就不抢。
                let any_focused = app_retry_inner
                    .webview_windows()
                    .iter()
                    .any(|(label, win)| label.starts_with("overlay-") && win.is_focused().unwrap_or(false));
                if any_focused {
                    return;
                }
                if let Some(target) = app_retry_inner.get_webview_window(&retry_label) {
                    if target.is_visible().unwrap_or(false) {
                        let _ = target.set_focus();
                    }
                }
            });
        });
    }
    let _ = app.emit("xsnap:overlay-ready", &label);
    Ok(())
}

/// 覆盖层页面心跳：用于判断 WebView 是否仍能响应（卡死时由 Rust 兜底处理 Esc）。
#[tauri::command]
pub fn overlay_heartbeat(app: AppHandle, window: tauri::WebviewWindow) -> bool {
    let label = window.label().to_string();
    let state = app.state::<AppState>();
    let belongs = state
        .session
        .lock()
        .unwrap()
        .as_ref()
        .map(|session| session.labels.iter().any(|item| item == &label))
        .unwrap_or(false);
    if belongs {
        state.overlay_heartbeat_ms.store(crate::now_ms(), Ordering::SeqCst);
    }
    belongs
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
pub fn finish_session(app: AppHandle, window: tauri::WebviewWindow) {
    let label = window.label().to_string();
    let belongs_to_current = {
        let state = app.state::<AppState>();
        let guard = state.session.lock().unwrap();
        match guard.as_ref() {
            Some(session) => session.labels.iter().any(|item| item == &label),
            // 会话已清空时仍允许清理遗留窗口，避免真的留下关不掉的覆盖层。
            None => true,
        }
    };
    eprintln!("[xsnap] finish_session 调用：label={label} belongs={belongs_to_current}");
    if belongs_to_current {
        // 正常结束（Esc/复制/保存/贴图/长截图/录屏）：隐藏窗口保留复用。
        hide_session_windows(&app);
        restore_main_windows(&app);
    } else {
        // 旧会话页面的迟到关闭请求：只关闭它自己，不影响当前新会话。
        let _ = window.destroy();
    }
}

#[tauri::command]
pub fn start_capture_command(app: AppHandle) {
    start_capture(&app);
}

#[cfg(test)]
mod tests {
    use super::normalize_monitor_geometry_for;

    #[test]
    fn windows_physical_pixels_normalize_to_logical_dip() {
        // 1920x1080 @150% -> 1280x720 逻辑像素
        assert_eq!(
            normalize_monitor_geometry_for(0, 0, 1920, 1080, 1.5, true),
            (0, 0, 1280, 720)
        );
        // 3840x2160 @200% -> 1920x1080
        assert_eq!(
            normalize_monitor_geometry_for(0, 0, 3840, 2160, 2.0, true),
            (0, 0, 1920, 1080)
        );
        // 2560x1440 @125% -> 2048x1152
        assert_eq!(
            normalize_monitor_geometry_for(2560, 0, 2560, 1440, 1.25, true),
            (2048, 0, 2048, 1152)
        );
    }

    #[test]
    fn mixed_dpi_multi_monitor_origins_are_normalized_independently() {
        // 主屏 3840@150% 占物理 x 0..3840；副屏 1920@100% 物理 x=3840
        assert_eq!(
            normalize_monitor_geometry_for(3840, 0, 1920, 1080, 1.0, true),
            (3840, 0, 1920, 1080)
        );
        assert_eq!(
            normalize_monitor_geometry_for(-1920, 0, 1920, 1080, 1.0, true),
            (-1920, 0, 1920, 1080)
        );
    }

    #[test]
    fn invalid_or_missing_scale_falls_back_to_one() {
        assert_eq!(
            normalize_monitor_geometry_for(0, 0, 1920, 1080, 0.0, true),
            (0, 0, 1920, 1080)
        );
        assert_eq!(
            normalize_monitor_geometry_for(0, 0, 1920, 1080, f64::NAN, true),
            (0, 0, 1920, 1080)
        );
        // 非 Windows 平台原始值已经是逻辑坐标，不做除法
        assert_eq!(
            normalize_monitor_geometry_for(0, 0, 1920, 1080, 2.0, false),
            (0, 0, 1920, 1080)
        );
    }
}
